//! merge page.

use super::{
    card, cfg_badge, filled_frame, generate_mod_id, muted_label, muted_small, page_header,
    pick_folder, primary_button, small_hover_button, vscroll, App, GameRunningGate, JobMsg,
    MergeState, ModData, Modal, Page, PathBuf, ACCENT, CFG_RED, MUTED, SUCCESS, TITLEBAR, WARNING,
};
use modforge_core::mod_merge::{
    self as mm, AdbChange, AdbEntryStatus, Choice, ConflictKind, LooseStrategy, MergeMeta,
    MergeOptions,
};

fn mod_title(m: &ModData) -> String {
    if m.name.trim().is_empty() {
        m.id.clone()
    } else {
        m.name.clone()
    }
}

struct ModRow {
    index: usize,
    id: String,
    title: String,
    items: usize,
    config: usize,
    text: usize,
    icons: usize,
}

impl App {
    pub(crate) fn merge_add_sources(&mut self, files: Vec<PathBuf>) {
        for f in files {
            if !self.merge.sources.contains(&f) {
                self.merge.sources.push(f);
            }
        }
        self.merge.plan = None;
        self.merge.choices.clear();
    }

    fn merge_mods_section(&mut self, ui: &mut egui::Ui) {
        card(ui, "Merge mods", |ui| self.merge_mods_body(ui));
    }

    fn selected_mod_ids(&self) -> Vec<String> {
        self.forge
            .as_ref()
            .map(|f| {
                f.mods
                    .iter()
                    .filter(|m| self.merge.mod_sel.contains(&m.id))
                    .map(|m| m.id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn merge_mods_reset_plan(&mut self) {
        self.merge.mod_plan = None;
        self.merge.mod_plan_ids.clear();
        self.merge.mod_choices.clear();
        self.merge.mod_custom.clear();
    }

    fn merge_mods_analyze(&mut self) {
        let Some(game_dir) = self.game_dir_or_warn() else {
            return;
        };
        let ids = self.selected_mod_ids();
        let plan = {
            let forge = self.forge();
            let sel: Vec<&ModData> = ids
                .iter()
                .filter_map(|id| forge.mods.iter().find(|m| &m.id == id))
                .collect();
            mm::plan_with(
                &sel,
                &game_dir,
                MergeOptions {
                    loose: self.merge.loose_strategy,
                },
            )
        };
        self.merge_mods_reset_plan();
        self.merge.mod_plan = Some(plan);
        self.merge.mod_plan_ids = ids;
    }

    fn merge_mods_run(&mut self) {
        let Some(game_dir) = self.game_dir_or_warn() else {
            return;
        };
        let ids = self.merge.mod_plan_ids.clone();
        let meta = MergeMeta {
            id: self.merge.mod_id.trim().to_owned(),
            name: self.merge.mod_name.trim().to_owned(),
            author: self.forge().user_config.user_name.clone(),
            version: "1.0".into(),
            created: modforge_core::util::today(),
        };
        let result = {
            let forge = self.forge();
            let sel: Vec<&ModData> = ids
                .iter()
                .filter_map(|id| forge.mods.iter().find(|m| &m.id == id))
                .collect();
            if sel.len() == ids.len() {
                mm::build_with(
                    &sel,
                    &game_dir,
                    &self.merge.mod_choices,
                    MergeOptions {
                        loose: self.merge.loose_strategy,
                    },
                    &meta,
                )
            } else {
                Err("A selected mod is no longer loaded. Analyze again.".to_owned())
            }
        };
        match result {
            Ok(out) => {
                let id = meta.id;
                let forge = self.forge_mut();
                forge.mods.push(out.data);
                let idx = forge.mods.len() - 1;
                self.mark_unexported(idx);
                self.merge.pending_copies = Some(super::PendingMergeCopies {
                    mod_id: id,
                    copies: out.copies,
                    provenance: out.provenance,
                });
                self.merge_mods_reset_plan();
                self.merge.mod_sel.clear();
                self.merge.mod_id.clear();
                self.start_export(idx, GameRunningGate::Ask, super::IncompleteLoadGate::Refuse);
            }
            Err(body) => {
                // Stale plan (a mod changed since Analyze) → refresh it.
                if body.contains("no longer loaded") {
                    self.merge_mods_reset_plan();
                }
                self.modal = Some(Modal::Message {
                    title: "Merge failed".into(),
                    body,
                });
            }
        }
    }

    fn merge_mods_body(&mut self, ui: &mut egui::Ui) {
        muted_small(
            ui,
            "Combine loaded mods into one new mod. Whatever only one mod touches, or where \
             mods agree, merges on its own. Where they disagree you pick the winner per \
             key / attribute, like a git merge. Your original mods stay untouched.",
        );
        ui.add_space(6.0);
        if !self.forge.as_ref().is_some_and(|f| f.mods_loaded) {
            muted_label(ui, "Mods aren't loaded yet.");
            if ui.button("Load mods").clicked() && self.game_dir_or_warn().is_some() {
                self.rescan_mods_announcing(true);
            }
            return;
        }
        let rows: Vec<ModRow> = self
            .forge()
            .mods
            .iter()
            .enumerate()
            .filter(|(_, m)| !m.id.is_empty() && m.id != "kdc2")
            .map(|(index, m)| ModRow {
                index,
                id: m.id.clone(),
                title: mod_title(m),
                items: m.items.len(),
                config: m.config.len(),
                text: m.localizations.values().map(indexmap::IndexMap::len).sum(),
                icons: m.icons.len(),
            })
            .collect();
        if rows.len() < 2 {
            muted_label(ui, "You need at least two loaded mods to merge.");
            return;
        }
        // Mods that disappeared (rescan/delete) drop out of the selection.
        self.merge
            .mod_sel
            .retain(|id| rows.iter().any(|r| &r.id == id));

        // ── 1. pick mods ────────────────────────────────────────────
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("1 · Pick mods").strong().color(ACCENT));
            if small_hover_button(ui, "All", "Select every loaded mod") {
                self.merge.mod_sel = rows.iter().map(|r| r.id.clone()).collect();
            }
            if small_hover_button(ui, "None", "Clear the selection") {
                self.merge.mod_sel.clear();
            }
            cfg_badge(ui, &format!("{} selected", self.merge.mod_sel.len()), MUTED);
        });
        let mut open_mod: Option<usize> = None;
        vscroll("merge_mod_rows", 210.0).show(ui, |ui| {
            for row in &rows {
                filled_frame(TITLEBAR, 6.0, (8, 4)).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        let mut on = self.merge.mod_sel.contains(&row.id);
                        if ui
                            .checkbox(&mut on, egui::RichText::new(&row.title).strong())
                            .changed()
                        {
                            if on {
                                self.merge.mod_sel.insert(row.id.clone());
                            } else {
                                self.merge.mod_sel.remove(&row.id);
                            }
                        }
                        muted_small(ui, row.id.clone());
                        for (n, label) in [
                            (row.items, "items"),
                            (row.config, "config"),
                            (row.text, "text"),
                            (row.icons, "icons"),
                        ] {
                            if n > 0 {
                                cfg_badge(ui, &format!("{n} {label}"), MUTED);
                            }
                        }
                        if small_hover_button(ui, "Edit", "Open this mod in the editor") {
                            open_mod = Some(row.index);
                        }
                    });
                });
                ui.add_space(2.0);
            }
        });
        if let Some(i) = open_mod {
            self.open_mod_edit(i);
            return;
        }
        let ids = self.selected_mod_ids();
        if self.merge.mod_plan.is_some() && ids != self.merge.mod_plan_ids {
            self.merge_mods_reset_plan(); // selection changed: plan is stale
        }

        // ── 2. analyze ──────────────────────────────────────────────
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("Loose-file collisions:");
            for (strategy, hint) in [
                (LooseStrategy::Manual, "Pick the winner per file (default, nothing silent)"),
                (LooseStrategy::Whatever, "Last mod in merge order wins, others overwritten"),
                (LooseStrategy::KeepAll, "Keep every version renamed name__<modid>.ext (licences/docs; renamed game files won't load under the original path)"),
                (LooseStrategy::SumBy, "Combine text files into one with a section per mod (documentation; binary falls back to keep-all)"),
            ] {
                if ui
                    .radio(self.merge.loose_strategy == strategy, strategy.label())
                    .on_hover_text(hint)
                    .clicked()
                    && self.merge.loose_strategy != strategy
                {
                    self.merge.loose_strategy = strategy;
                    self.merge_mods_reset_plan();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("2 · Analyze").strong().color(ACCENT));
            let can = ids.len() >= 2 && self.busy.is_none();
            if ui
                .add_enabled(can, egui::Button::new("Find conflicts"))
                .on_hover_text("Compares the selected mods; nothing is changed yet")
                .clicked()
            {
                self.merge_mods_analyze();
            }
            if ids.len() < 2 {
                muted_small(ui, "select at least two mods");
            }
            if ui
                .button("Open Conflict Checker")
                .on_hover_text(
                    "Scans installed paks for files several mods ship. Run it for the full picture, including mods outside your selection.",
                )
                .clicked()
            {
                self.navigate(Page::Conflicts);
            }
        });
        // Overlap data from the last Conflict Checker scan, if any.
        if let Some(report) = &self.conflict_report {
            let labels: Vec<String> = self
                .forge()
                .mods
                .iter()
                .filter(|m| self.merge.mod_sel.contains(&m.id))
                .map(mod_title)
                .collect();
            let is_sel = |l: &str| labels.iter().any(|n| l.ends_with(n.as_str()));
            let (mut inside, mut outside) = (0usize, 0usize);
            for (mods, files) in &report.groups {
                let sel = mods.iter().filter(|l| is_sel(l)).count();
                if sel == 0 {
                    continue;
                }
                if sel < mods.len() {
                    outside += files.len();
                } else {
                    inside += files.len();
                }
            }
            muted_small(
                ui,
                format!(
                    "Last Conflict Checker scan: {inside} pak file(s) shared between your selected mods, {outside} also shipped by mods outside the selection (those stay conflicts after merging)."
                ),
            );
        } else {
            muted_small(ui, "Tip: run the Conflict Checker once to also see pak-file overlaps with other installed mods.");
        }

        let Some(plan) = self.merge.mod_plan.take() else {
            return;
        };
        let labels: Vec<String> = self
            .merge
            .mod_plan_ids
            .iter()
            .map(|id| {
                self.forge()
                    .mods
                    .iter()
                    .find(|m| &m.id == id)
                    .map_or_else(|| id.clone(), mod_title)
            })
            .collect();
        self.merge_mods_plan_ui(ui, &plan, &labels);
        self.merge.mod_plan = Some(plan);
    }

    fn merge_mods_plan_ui(
        &mut self,
        ui: &mut egui::Ui,
        plan: &mm::ModMergePlan,
        labels: &[String],
    ) {
        let st = &plan.stats;
        let unresolved = plan
            .conflicts
            .iter()
            .filter(|c| !self.merge.mod_choices.contains_key(&c.key))
            .count();
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            cfg_badge(ui, &format!("{} items", st.items), MUTED);
            cfg_badge(ui, &format!("{} config", st.config), MUTED);
            cfg_badge(ui, &format!("{} text", st.localization), MUTED);
            cfg_badge(ui, &format!("{} icons", st.icons), MUTED);
            cfg_badge(ui, &format!("{} files", st.files), MUTED);
            if st.textures > 0 {
                cfg_badge(ui, &format!("{} textures", st.textures), MUTED);
            }
            if st.audio > 0 {
                cfg_badge(ui, &format!("{} audio", st.audio), MUTED);
            }
            if st.identical > 0 {
                cfg_badge(
                    ui,
                    &format!("{} identical duplicates", st.identical),
                    SUCCESS,
                );
            }
            if st.duplicate_ids > 0 {
                cfg_badge(ui, &format!("{} duplicate ids", st.duplicate_ids), WARNING);
            }
            if st.auto_merged_items > 0 {
                cfg_badge(
                    ui,
                    &format!("{} items auto-merged", st.auto_merged_items),
                    SUCCESS,
                );
            }
            let adb_auto: usize = plan.adb_diffs.iter().map(mm::AdbFileDiff::auto_count).sum();
            if adb_auto > 0 {
                cfg_badge(
                    ui,
                    &format!("{adb_auto} .adb entries auto-merged vs vanilla"),
                    SUCCESS,
                );
            }
            if plan.conflicts.is_empty() {
                cfg_badge(ui, "no conflicts", SUCCESS);
            } else if unresolved == 0 {
                cfg_badge(ui, "all conflicts resolved", SUCCESS);
            } else {
                cfg_badge(
                    ui,
                    &format!("{unresolved} of {} to resolve", plan.conflicts.len()),
                    CFG_RED,
                );
            }
        });
        if !plan.warnings.is_empty() {
            ui.add_space(4.0);
            egui::CollapsingHeader::new(
                egui::RichText::new(format!("⚠ {} warning(s)", plan.warnings.len())).color(WARNING),
            )
            .id_salt("merge_mods_warnings")
            .show(ui, |ui| {
                for w in &plan.warnings {
                    muted_small(ui, format!("• {w}"));
                }
                if ui.small_button("Open Conflict Checker").clicked() {
                    self.navigate(Page::Conflicts);
                }
            });
        }

        // ── 3. conflicts (git-diff style hunks) ─────────────────────
        if !plan.conflicts.is_empty() || !plan.adb_diffs.is_empty() {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("3 · Resolve").strong().color(ACCENT));
                muted_small(ui, "Green + wins, red − is dropped. Pick a line, or type your own value where allowed.");
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Take everything from:");
                for (mi, label) in labels.iter().enumerate() {
                    if small_hover_button(
                        ui,
                        label.as_str(),
                        "Resolve every open conflict with this mod's version",
                    ) {
                        for c in &plan.conflicts {
                            if !self.merge.mod_choices.contains_key(&c.key)
                                && c.candidates.iter().any(|x| x.mod_index == mi)
                            {
                                self.merge
                                    .mod_choices
                                    .insert(c.key.clone(), Choice::Mod(mi));
                            }
                        }
                    }
                }
                if plan
                    .conflicts
                    .iter()
                    .any(|c| c.kind == ConflictKind::DuplicateId)
                    && small_hover_button(
                        ui,
                        "Keep both (all duplicate ids)",
                        "Keep every path's version; both load in game",
                    )
                {
                    for c in &plan.conflicts {
                        if c.kind == ConflictKind::DuplicateId {
                            self.merge
                                .mod_choices
                                .insert(c.key.clone(), Choice::KeepBoth);
                        }
                    }
                }
                if small_hover_button(ui, "Reset", "Forget all picks") {
                    self.merge.mod_choices.clear();
                    self.merge.mod_custom.clear();
                }
            });
            // .adb entries get the side-by-side 3-way view
            // (vanilla | each mod); the rest keep diff hunks.
            for diff in &plan.adb_diffs {
                self.merge_adb_diff_ui(ui, diff, labels);
                ui.add_space(6.0);
            }
            let other: Vec<&mm::Conflict> = plan
                .conflicts
                .iter()
                .filter(|c| c.kind != ConflictKind::Adb)
                .collect();
            if !other.is_empty() {
                vscroll(
                    "merge_mods_conflicts",
                    self.page_list_height(520.0).min(380.0),
                )
                .show(ui, |ui| {
                    for c in other {
                        self.merge_conflict_hunk(ui, c, labels);
                        ui.add_space(4.0);
                    }
                });
            }
        }

        // ── 4. merge ────────────────────────────────────────────────
        ui.add_space(8.0);
        ui.label(egui::RichText::new("4 · Merge").strong().color(ACCENT));
        if self.merge.mod_name.trim().is_empty() {
            self.merge.mod_name = "Merged Mod".into();
        }
        if self.merge.mod_id.trim().is_empty() {
            self.merge.mod_id = generate_mod_id("merged_mod", 8);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Name:");
            ui.add(egui::TextEdit::singleline(&mut self.merge.mod_name).desired_width(200.0));
            ui.label("Id:");
            ui.add(egui::TextEdit::singleline(&mut self.merge.mod_id).desired_width(200.0));
            if small_hover_button(ui, "↻", "New random id") {
                let base = self.merge.mod_name.clone();
                self.merge.mod_id = generate_mod_id(&base, 8);
            }
        });
        let id = self.merge.mod_id.trim().to_owned();
        let problem: Option<String> = if !modforge_core::mods::mod_id_valid(&id) {
            Some("Id must be lowercase letters and underscores, starting with a letter.".into())
        } else if self.forge().mods.iter().any(|m| m.id == id) {
            Some("A loaded mod already uses this id.".into())
        } else if self
            .forge
            .as_ref()
            .map(|f| f.user_config.game_dir.clone())
            .filter(|g| !g.trim().is_empty())
            .is_some_and(|g| modforge_core::paths::mod_folder(&g, &id).exists())
        {
            Some("A mod folder with this id already exists.".into())
        } else if self.merge.mod_name.trim().is_empty() {
            Some("Give the merged mod a name.".into())
        } else if unresolved > 0 {
            Some(format!("{unresolved} conflict(s) still need a pick."))
        } else {
            None
        };
        ui.horizontal(|ui| {
            let can = problem.is_none() && self.busy.is_none();
            if ui
                .add_enabled_ui(can, |ui| primary_button(ui, "Merge into new mod"))
                .inner
                .clicked()
            {
                self.merge_mods_run();
            }
            if let Some(p) = &problem {
                muted_small(ui, p.clone());
            } else {
                muted_small(ui, "Creates the mod and exports it right away.");
            }
        });
    }

    /// Side-by-side 3-way view for one smart-merged `.adb`:
    /// vanilla column plus one column per mod, per differing
    /// fragment/attribute entry. Auto-merged entries (only
    /// one distinct change vs vanilla) are counted and can be
    /// listed/overridden; conflicts need a Keep pick.
    fn merge_adb_diff_ui(&mut self, ui: &mut egui::Ui, diff: &mm::AdbFileDiff, labels: &[String]) {
        filled_frame(TITLEBAR, 8.0, (10, 8)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                cfg_badge(ui, "Animation DB", ACCENT);
                ui.label(
                    egui::RichText::new(&diff.dest)
                        .strong()
                        .color(ACCENT)
                        .monospace(),
                );
                if diff.vanilla_found {
                    cfg_badge(ui, "vanilla base found", SUCCESS);
                } else {
                    cfg_badge(ui, "no vanilla copy found", WARNING);
                }
                cfg_badge(ui, &format!("{} auto-merged", diff.auto_count()), SUCCESS);
                if diff.conflict_count() > 0 {
                    cfg_badge(
                        ui,
                        &format!("{} conflict(s)", diff.conflict_count()),
                        CFG_RED,
                    );
                }
                cfg_badge(ui, &format!("{} agreed", diff.agreed), MUTED);
                if diff.identical_to_vanilla {
                    cfg_badge(ui, "identical to vanilla — changes nothing", WARNING);
                }
            });
            muted_small(
                ui,
                if diff.vanilla_found {
                    "Vanilla is the base: entries identical to it never conflict, a change \
                     only one mod made is auto-taken, distinct changes from several mods \
                     need a pick. Green tokens differ from vanilla."
                } else {
                    "No vanilla copy in the game Data folder/paks, so entries compare \
                     mod against mod only. Set the game folder to get the 3-way view."
                },
            );
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.merge.adb_show_auto, "Show auto-merged entries");
                if small_hover_button(
                    ui,
                    "Accept all auto",
                    "Forget overrides on auto-merged entries of this file",
                ) {
                    for e in &diff.entries {
                        if matches!(e.status, AdbEntryStatus::AutoTaken(_)) {
                            self.merge.mod_choices.remove(&e.key);
                        }
                    }
                }
                ui.label("Take this file from:");
                for (mi, label) in labels.iter().enumerate() {
                    if small_hover_button(
                        ui,
                        label.as_str(),
                        "Pick this mod's side for every entry of this file",
                    ) {
                        for e in &diff.entries {
                            if e.sides.iter().any(|side| side.mod_index == mi) {
                                self.merge
                                    .mod_choices
                                    .insert(e.key.clone(), Choice::Mod(mi));
                            }
                        }
                    }
                }
                if small_hover_button(ui, "Reset file picks", "Forget picks for this file") {
                    for e in &diff.entries {
                        self.merge.mod_choices.remove(&e.key);
                    }
                }
            });
            let shown: Vec<usize> = diff
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    e.status == AdbEntryStatus::Conflict
                        || self.merge.adb_show_auto
                        || self.merge.mod_choices.contains_key(&e.key)
                })
                .map(|(i, _)| i)
                .collect();
            if shown.is_empty() {
                muted_small(
                    ui,
                    "Nothing to pick here — every differing entry auto-merged against vanilla.",
                );
                return;
            }
            // Virtualized: a full database can differ in
            // hundreds of entries; only visible rows render.
            egui::ScrollArea::vertical()
                .id_salt(format!("adb_diff_{}", diff.dest))
                .max_height(self.page_list_height(520.0).min(420.0))
                .show_rows(ui, 118.0, shown.len(), |ui, range| {
                    for &i in &shown[range] {
                        self.merge_adb_entry_row(ui, &diff.entries[i], diff.vanilla_found, labels);
                    }
                });
        });
    }

    fn merge_adb_entry_row(
        &mut self,
        ui: &mut egui::Ui,
        entry: &mm::AdbEntryDiff,
        vanilla_found: bool,
        labels: &[String],
    ) {
        let choice = self.merge.mod_choices.get(&entry.key).cloned();
        ui.horizontal_wrapped(|ui| {
            match entry.status {
                AdbEntryStatus::AutoTaken(mi) => {
                    let who = labels.get(mi).map_or("?", String::as_str);
                    cfg_badge(ui, &format!("auto: {who}"), SUCCESS);
                }
                AdbEntryStatus::Conflict => {
                    if choice.is_some() {
                        cfg_badge(ui, "resolved", SUCCESS);
                    } else {
                        cfg_badge(ui, "pick one", CFG_RED);
                    }
                }
            }
            ui.label(
                egui::RichText::new(&entry.title)
                    .strong()
                    .color(ACCENT)
                    .monospace()
                    .small(),
            );
        });
        let columns = labels.len() + 1;
        let col_w = (ui.available_width() / columns as f32 - 6.0).max(120.0);
        let vanilla_tokens: Vec<&str> = entry
            .vanilla
            .as_deref()
            .map(|v| v.split(" · ").collect())
            .unwrap_or_default();
        ui.horizontal_top(|ui| {
            // Vanilla column.
            ui.vertical(|ui| {
                ui.set_width(col_w);
                ui.label(
                    egui::RichText::new(if vanilla_found {
                        "Vanilla (base game)"
                    } else {
                        "Vanilla — not found"
                    })
                    .strong()
                    .small()
                    .color(MUTED),
                );
                match &entry.vanilla {
                    Some(summary) => {
                        ui.label(
                            egui::RichText::new(summary)
                                .monospace()
                                .small()
                                .color(MUTED),
                        );
                    }
                    None => muted_small(
                        ui,
                        if vanilla_found {
                            "(not in vanilla)"
                        } else {
                            "(no vanilla copy)"
                        },
                    ),
                }
            });
            // One column per mod, aligned across rows.
            for (mi, label) in labels.iter().enumerate() {
                ui.vertical(|ui| {
                    ui.set_width(col_w);
                    let side = entry.sides.iter().find(|side| side.mod_index == mi);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(label).strong().small());
                        if let Some(side) = side {
                            let color = match side.change {
                                AdbChange::Unchanged => MUTED,
                                AdbChange::Changed | AdbChange::Added => SUCCESS,
                                AdbChange::Removed => CFG_RED,
                                AdbChange::Unknown => WARNING,
                            };
                            cfg_badge(ui, side.change.label(), color);
                        }
                    });
                    match side {
                        None => muted_small(ui, "— not in this mod (kept)"),
                        Some(side) => {
                            let selected = choice == Some(Choice::Mod(mi))
                                || (choice.is_none()
                                    && entry.status == AdbEntryStatus::AutoTaken(mi));
                            if ui.radio(selected, "Keep").clicked() {
                                self.merge
                                    .mod_choices
                                    .insert(entry.key.clone(), Choice::Mod(mi));
                            }
                            // Token diff vs vanilla: new/changed
                            // tokens green, removed red.
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                for (n, token) in side.summary.split(" · ").enumerate() {
                                    if n > 0 {
                                        ui.label(egui::RichText::new("·").small().color(MUTED));
                                    }
                                    let color = if side.change == AdbChange::Removed {
                                        CFG_RED
                                    } else if vanilla_tokens.contains(&token) {
                                        MUTED
                                    } else {
                                        SUCCESS
                                    };
                                    ui.label(
                                        egui::RichText::new(token).monospace().small().color(color),
                                    );
                                }
                            });
                        }
                    }
                });
            }
        });
        ui.separator();
    }

    fn merge_conflict_hunk(&mut self, ui: &mut egui::Ui, c: &mm::Conflict, labels: &[String]) {
        let current = self.merge.mod_choices.get(&c.key).cloned();
        filled_frame(TITLEBAR, 8.0, (10, 8)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                cfg_badge(
                    ui,
                    c.kind.label(),
                    if matches!(c.kind, ConflictKind::Config) {
                        ACCENT
                    } else {
                        MUTED
                    },
                );
                ui.label(
                    egui::RichText::new(&c.title)
                        .strong()
                        .color(ACCENT)
                        .monospace(),
                );
                muted_small(ui, c.context.clone());
                if current.is_some() {
                    cfg_badge(ui, "resolved", SUCCESS);
                } else {
                    cfg_badge(ui, "pick one", CFG_RED);
                }
            });
            if c.kind == ConflictKind::DuplicateId {
                let selected = current == Some(Choice::KeepBoth);
                if ui
                    .radio(selected, "Keep both paths (both load in game)")
                    .clicked()
                {
                    self.merge
                        .mod_choices
                        .insert(c.key.clone(), Choice::KeepBoth);
                }
                muted_small(ui, "…or keep only one mod's version:");
            }
            if c.kind == ConflictKind::File {
                ui.horizontal_wrapped(|ui| {
                    muted_small(ui, "…or automated for this file:");
                    for strategy in [
                        LooseStrategy::Whatever,
                        LooseStrategy::KeepAll,
                        LooseStrategy::SumBy,
                    ] {
                        if ui
                            .radio(current == Some(Choice::Loose(strategy)), strategy.label())
                            .clicked()
                        {
                            self.merge
                                .mod_choices
                                .insert(c.key.clone(), Choice::Loose(strategy));
                        }
                    }
                });
            }
            for cand in &c.candidates {
                let selected = current == Some(Choice::Mod(cand.mod_index));
                let (sign, color, fill) = if selected {
                    (
                        "+",
                        SUCCESS,
                        egui::Color32::from_rgba_unmultiplied(80, 220, 120, 26),
                    )
                } else {
                    (
                        "−",
                        CFG_RED,
                        egui::Color32::from_rgba_unmultiplied(255, 60, 60, 24),
                    )
                };
                filled_frame(fill, 4.0, (6, 3)).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        if ui.radio(selected, "Keep").clicked() {
                            self.merge
                                .mod_choices
                                .insert(c.key.clone(), Choice::Mod(cand.mod_index));
                        }
                        let who = labels.get(cand.mod_index).map_or("?", String::as_str);
                        ui.label(
                            egui::RichText::new(format!("{sign} {who}: {}", cand.value))
                                .color(color)
                                .monospace(),
                        );
                    });
                });
            }
            if c.editable {
                let is_custom = matches!(current, Some(Choice::Custom(_)));
                ui.horizontal_wrapped(|ui| {
                    if ui.radio(is_custom, "Custom").clicked() && !is_custom {
                        let seed = self
                            .merge
                            .mod_custom
                            .get(&c.key)
                            .cloned()
                            .or_else(|| c.candidates.first().map(|x| x.value.clone()))
                            .unwrap_or_default();
                        self.merge.mod_custom.insert(c.key.clone(), seed.clone());
                        self.merge
                            .mod_choices
                            .insert(c.key.clone(), Choice::Custom(seed));
                    }
                    let buf = self.merge.mod_custom.entry(c.key.clone()).or_default();
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut *buf)
                            .hint_text("your own value")
                            .desired_width(260.0),
                    );
                    if resp.changed() {
                        let text = buf.clone();
                        if text.is_empty() {
                            self.merge.mod_choices.remove(&c.key);
                        } else {
                            self.merge
                                .mod_choices
                                .insert(c.key.clone(), Choice::Custom(text));
                        }
                    }
                });
            }
        });
    }

    pub(super) fn merge_page(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            &self.t("ui_merge"),
            "Merge mods or paks; conflicts are picked, never silently dropped.",
        );
        self.merge_mods_section(ui);
        ui.add_space(12.0);
        ui.label(egui::RichText::new("Merge .pak files").strong().size(16.0));
        muted_label(ui, "Merge several .pak files into one. Identical duplicates merge automatically; entries with different content are conflicts you resolve by picking the winning source.");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Add paks…").clicked()
                && let Some(files) = rfd::FileDialog::new()
                    .add_filter("Pak", &["pak", "zip"])
                    .pick_files()
            {
                self.merge_add_sources(files);
            }
            if ui.button("Add folder…").clicked()
                && let Some(dir) = pick_folder()
            {
                // Recursive walk can be slow on big/network
                // folders: scan on a worker, not in the frame.
                self.spawn_job("ui_loading", move |tx| {
                    let mut files = Vec::new();
                    modforge_core::pak::collect_files(&dir, &mut files);
                    files.retain(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak")));
                    files.sort();
                    let _ = tx.send(JobMsg::MergeSourcesFound(files));
                });
            }
            if ui.button("Clear").clicked() {
                self.merge = MergeState::default();
            }
        });
        let mut remove: Option<usize> = None;
        for (i, source) in self.merge.sources.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("{}. {}", i + 1, source.display()));
                if ui.small_button("✕").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.merge.sources.remove(i);
            self.merge.plan = None;
            self.merge.choices.clear();
        }
        if self.merge.sources.len() >= 2
            && ui
                .add_enabled(self.busy.is_none(), egui::Button::new("Analyze"))
                .clicked()
        {
            // plan_merge reads every entry of every source pak:
            // worker thread, result via JobMsg::MergePlanDone.
            let sources = self.merge.sources.clone();
            self.spawn_job("ui_loading", move |tx| {
                let result = modforge_core::pak::plan_merge(&sources).map(Box::new);
                let _ = tx.send(JobMsg::MergePlanDone(result));
            });
        }
        // Take the plan so rendering needs no clones; restored at
        // the end of the page. Conflict keys borrow from it.
        let Some(plan) = self.merge.plan.take() else {
            return;
        };
        let conflicts = plan.conflicts();
        ui.add_space(8.0);
        ui.label(format!(
            "{} entries, {} identical duplicate(s) auto-merged, {} conflict(s)",
            plan.entries.len(),
            self.merge.identical,
            conflicts.len()
        ));
        if !conflicts.is_empty() {
            ui.label(
                egui::RichText::new("Resolve conflicts — pick the winning source:")
                    .strong()
                    .color(WARNING),
            );
            vscroll("conflict_keys", self.page_list_height(320.0)).show(ui, |ui| {
                for key in &conflicts {
                    let display = plan.display_names.get(*key).unwrap_or(key);
                    ui.monospace(display.as_str());
                    ui.horizontal_wrapped(|ui| {
                        for candidate in &plan.entries[*key] {
                            let source_name =
                                plan.sources[candidate.source].file_name().map_or_else(
                                    || {
                                        std::borrow::Cow::Owned(format!(
                                            "source {}",
                                            candidate.source + 1
                                        ))
                                    },
                                    |n| n.to_string_lossy(),
                                );
                            let selected =
                                self.merge.choices.get(key.as_str()) == Some(&candidate.source);
                            if ui
                                .selectable_label(
                                    selected,
                                    format!("{} ({} bytes)", source_name, candidate.size),
                                )
                                .clicked()
                            {
                                match self.merge.choices.get_mut(key.as_str()) {
                                    Some(choice) => *choice = candidate.source,
                                    None => {
                                        self.merge.choices.insert((*key).clone(), candidate.source);
                                    }
                                }
                            }
                        }
                    });
                }
            });
        }
        let unresolved = conflicts
            .iter()
            .filter(|k| !self.merge.choices.contains_key(k.as_str()))
            .count();
        ui.horizontal(|ui| {
            ui.label("Output:");
            ui.add(egui::TextEdit::singleline(&mut self.merge.output).desired_width(380.0));
            if ui.button("Save as…").clicked()
                && let Some(f) = rfd::FileDialog::new()
                    .add_filter("Pak", &["pak"])
                    .set_file_name("merged.pak")
                    .save_file()
            {
                self.merge.output = f.display().to_string();
            }
        });
        let can_merge =
            unresolved == 0 && !self.merge.output.trim().is_empty() && self.busy.is_none();
        if ui
            .add_enabled(can_merge, egui::Button::new("Merge"))
            .clicked()
        {
            // Writing the merged pak (read-back verified) is
            // worker work; the plan moves into the job and a
            // fresh Analyze is needed afterwards, which also
            // keeps a stale plan from being merged twice.
            let dest = PathBuf::from(self.merge.output.trim());
            let choices = self.merge.choices.clone();
            // busy was checked above, so spawn cannot refuse.
            self.spawn_job("ui_loading", move |tx| {
                let result = modforge_core::pak::execute_merge(&plan, &choices, &dest);
                let _ = tx.send(JobMsg::MergeDone(dest, result));
            });
            return;
        } else if unresolved > 0 {
            ui.label(
                egui::RichText::new(format!("{unresolved} conflict(s) still unresolved"))
                    .color(WARNING),
            );
        }
        self.merge.plan = Some(plan);
    }
}
