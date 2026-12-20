//! merge page.

use super::{
    card, cfg_badge, filled_frame, generate_mod_id, muted_label, muted_small, page_header,
    pick_folder, primary_button, small_hover_button, vscroll, App, GameRunningGate, JobMsg,
    MergeState, ModData, Modal, Page, PathBuf, ACCENT, CFG_RED, MUTED, SUCCESS, TEXT, TITLEBAR,
    WARNING,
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

/// Readable fixed column width for a side that actually
/// changed something. Columns never divide the available
/// width (that squished 3+ mods into unreadable slivers);
/// overflow goes to horizontal scrolling instead.
const ADB_COL_W: f32 = 320.0;
/// Narrow column for a side identical to vanilla in every
/// entry of the file: header + "= vanilla" is all it shows.
const ADB_COL_NARROW_W: f32 = 168.0;
const ADB_COL_GAP: f32 = 10.0;

/// One column of the `.adb` side-by-side view. `mod_index`
/// `None` is the vanilla column. A mod that does not ship
/// the file at all gets no column.
struct AdbColumn {
    mod_index: Option<usize>,
    width: f32,
}

fn adb_columns(diff: &mm::AdbFileDiff, label_count: usize) -> Vec<AdbColumn> {
    let mut columns = vec![AdbColumn {
        mod_index: None,
        width: if diff.vanilla_found {
            ADB_COL_W
        } else {
            ADB_COL_NARROW_W
        },
    }];
    for mi in 0..label_count {
        let mut present = false;
        let mut changed = false;
        for entry in &diff.entries {
            for side in &entry.sides {
                if side.mod_index == mi {
                    present = true;
                    changed |= side.change != AdbChange::Unchanged;
                }
            }
        }
        if present {
            columns.push(AdbColumn {
                mod_index: Some(mi),
                width: if changed { ADB_COL_W } else { ADB_COL_NARROW_W },
            });
        }
    }
    columns
}

/// Wrapped lines `text` needs in `width` at roughly
/// `char_w` px per char (proportional text estimate; token
/// summaries use exact galley layout instead).
fn adb_wrapped_lines(text: &str, width: f32, char_w: f32) -> usize {
    let chars_per_line = ((width / char_w).floor().max(8.0)) as usize;
    text.chars().count().max(1).div_ceil(chars_per_line)
}

/// Explicit absence note for a mod column with no side.
fn adb_absent_note(label: &str) -> String {
    format!(
        "\u{2715} absent in {label} \u{2014} entry not in this mod (older base?); \
         absence is not a deletion, merged keeps it"
    )
}

/// Explicit deletion note for a removed attribute side.
fn adb_removed_note(label: &str) -> String {
    format!("\u{2715} deleted \u{2014} attribute removed by {label}")
}

/// Row height estimate for virtualization offsets: title +
/// tallest column cell + separator. Token summaries use
/// exact galley height via `token_height` (same layout job
/// the cell renders); headers/notes are estimated with
/// slack. Visible rows render at natural height, so an
/// estimate error only shifts spacers, never clips.
fn adb_entry_height(
    entry: &mm::AdbEntryDiff,
    columns: &[AdbColumn],
    labels: &[String],
    token_height: &mut impl FnMut(&str, f32) -> f32,
) -> f32 {
    const SPACING: f32 = 8.0; // style item_spacing.y
    const HEADER_LINE: f32 = 22.0;
    const NOTE_LINE: f32 = 19.0;
    let total_width: f32 = columns.iter().map(|c| c.width).sum::<f32>()
        + ADB_COL_GAP * columns.len().saturating_sub(1) as f32;
    let mut tallest = 0.0f32;
    for column in columns {
        let inner = column.width - 16.0;
        // Frame inner margin (6 top + 6 bottom).
        let mut cell = 12.0;
        match column.mod_index {
            None => {
                cell += HEADER_LINE + SPACING;
                cell += match &entry.vanilla {
                    Some(summary) => token_height(summary, column.width),
                    None => NOTE_LINE * 2.0,
                };
            }
            Some(mi) => {
                let label = labels.get(mi).map_or("?", String::as_str);
                let side = entry.sides.iter().find(|side| side.mod_index == mi);
                let badge = side.map_or("", |side| side.change.label());
                let header_lines =
                    adb_wrapped_lines(&format!("{label} {badge}"), inner, 7.5).max(1);
                cell += header_lines as f32 * HEADER_LINE + SPACING;
                match side {
                    None => {
                        cell += adb_wrapped_lines(&adb_absent_note(label), inner, 6.8) as f32
                            * NOTE_LINE;
                    }
                    Some(side) => {
                        // Keep radio.
                        cell += 22.0 + SPACING;
                        cell += match side.change {
                            AdbChange::Unchanged => NOTE_LINE,
                            AdbChange::Removed => {
                                adb_wrapped_lines(&adb_removed_note(label), inner, 6.8) as f32
                                    * NOTE_LINE
                                    + SPACING
                                    + token_height(&side.summary, column.width)
                            }
                            _ => token_height(&side.summary, column.width),
                        };
                    }
                }
            }
        }
        tallest = tallest.max(cell);
    }
    let title_lines = adb_wrapped_lines(&entry.title, (total_width - 120.0).max(120.0), 8.4);
    let title = title_lines as f32 * HEADER_LINE;
    // Title + spacing + cells + separator + slack.
    (title + SPACING + tallest + 17.0 + 6.0).max(118.0)
}

/// Rows intersecting `[view_min, view_max]` in content
/// coordinates, given cumulative row `offsets`
/// (`offsets.len() == rows + 1`). Flattened virtualization:
/// the page scrolls as a whole, only rows near the page
/// viewport render, spacers stand in for the rest.
fn adb_visible_range(offsets: &[f32], view_min: f32, view_max: f32) -> (usize, usize) {
    let rows = offsets.len().saturating_sub(1);
    let first = offsets
        .partition_point(|&y| y < view_min)
        .saturating_sub(1)
        .min(rows);
    let last = offsets.partition_point(|&y| y < view_max).min(rows);
    (first, last.max(first))
}

/// Height of one deletion/absence line of `chars` chars
/// at `width` (reason text estimated, not formatted, so
/// virtualization offsets stay cheap for 1k+ absences).
fn adb_deletion_height(chars: usize, width: f32) -> f32 {
    let chars_per_line = ((width / 6.8).floor().max(8.0)) as usize;
    chars.max(1).div_ceil(chars_per_line) as f32 * 19.0 + 6.0
}

/// Token summary as one wrapping text job: tokens that
/// differ from vanilla green, removed red, shared muted.
/// One job wraps at token boundaries and breaks over-long
/// tokens, instead of a row of tiny labels.
fn adb_token_job(
    summary: &str,
    vanilla_tokens: &[&str],
    removed: bool,
    width: f32,
) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let font = egui::FontId::monospace(13.0);
    let mut job = LayoutJob::default();
    job.wrap.max_width = (width - 20.0).max(60.0);
    job.wrap.break_anywhere = true;
    for (n, token) in summary.split(" · ").enumerate() {
        if n > 0 {
            job.append(" · ", 0.0, TextFormat::simple(font.clone(), MUTED));
        }
        let color = if removed {
            CFG_RED
        } else if vanilla_tokens.contains(&token) {
            MUTED
        } else {
            SUCCESS
        };
        job.append(token, 0.0, TextFormat::simple(font.clone(), color));
    }
    job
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
                if !diff.deletions.is_empty() {
                    cfg_badge(
                        ui,
                        &format!("{} deletion(s)/absence(s)", diff.deletions.len()),
                        CFG_RED,
                    );
                }
                if diff.identical_to_vanilla {
                    cfg_badge(ui, "identical to vanilla — changes nothing", WARNING);
                }
            });
            muted_label(
                ui,
                if diff.vanilla_found {
                    "Vanilla is the base: entries identical to it never conflict, a change \
                     only one mod made is auto-taken, distinct changes from several mods \
                     need a pick. Green tokens differ from vanilla. The page scrolls \
                     as a whole; shift+scroll moves the columns sideways. Every \
                     deletion/absence is listed with its reason below the entries."
                } else {
                    "No vanilla copy in the game Data folder/paks, so entries compare \
                     mod against mod only. Set the game folder to get the 3-way view. \
                     The page scrolls as a whole; shift+scroll moves the columns \
                     sideways. Every deletion/absence is listed below the entries."
                },
            );
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.merge.adb_show_auto, "Show auto-merged entries");
                if !diff.deletions.is_empty() {
                    let mut show = !self.merge.adb_hide_deletions;
                    if ui
                        .checkbox(
                            &mut show,
                            format!("Show deletions & absences ({})", diff.deletions.len()),
                        )
                        .changed()
                    {
                        self.merge.adb_hide_deletions = !show;
                    }
                }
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
                muted_label(
                    ui,
                    "Nothing to pick here — every differing entry auto-merged against vanilla.",
                );
                self.merge_adb_deletions_ui(ui, diff, labels);
                return;
            }
            // Columns are fixed readable widths; a mod that
            // does not ship this file has no column, and one
            // identical to vanilla throughout is narrow.
            // Overflow scrolls sideways (shift+scroll or the
            // bottom scrollbar) instead of squishing.
            let columns = adb_columns(diff, labels.len());
            let total_width: f32 = columns.iter().map(|c| c.width).sum::<f32>()
                + ADB_COL_GAP * columns.len().saturating_sub(1) as f32;
            // Flattened virtualization: NO nested vertical
            // scroll. The old ScrollArea::both box sat inside
            // the page scroll, so its clip was the intersection
            // with the page viewport — when the box started
            // near the fold only its top lines were ever
            // visible and the wheel scrolled the inner box
            // instead of bringing the rest into view. Now the
            // entry list is as tall as its content, the page
            // scrolls as a whole, only rows near the page
            // viewport render (spacers stand in for the rest),
            // and a horizontal-only scroll area (full content
            // height) handles sideways column overflow; its
            // scrollbar sticks to the visible bottom.
            let heights: Vec<f32> = {
                use std::hash::{Hash as _, Hasher as _};
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                diff.dest.hash(&mut hasher);
                shown.hash(&mut hasher);
                labels.hash(&mut hasher);
                for column in &columns {
                    column.width.to_bits().hash(&mut hasher);
                    column.mod_index.hash(&mut hasher);
                }
                for &i in &shown {
                    let entry = &diff.entries[i];
                    entry.title.hash(&mut hasher);
                    entry.vanilla.hash(&mut hasher);
                    for side in &entry.sides {
                        side.mod_index.hash(&mut hasher);
                        side.summary.hash(&mut hasher);
                        side.change.label().hash(&mut hasher);
                    }
                }
                let key = format!("{}:{:x}", diff.dest, hasher.finish());
                self.merge
                    .adb_heights
                    .entry(key)
                    .or_insert_with(|| {
                        shown
                            .iter()
                            .map(|&i| {
                                adb_entry_height(
                                    &diff.entries[i],
                                    &columns,
                                    labels,
                                    &mut |summary: &str, width: f32| {
                                        ui.fonts_mut(|fonts| {
                                            fonts.layout_job(adb_token_job(
                                                summary,
                                                &[],
                                                false,
                                                width,
                                            ))
                                        })
                                        .size()
                                        .y
                                    },
                                )
                            })
                            .collect()
                    })
                    .clone()
            };
            let mut offsets = Vec::with_capacity(heights.len() + 1);
            offsets.push(0.0f32);
            for h in &heights {
                offsets.push(offsets.last().copied().unwrap_or(0.0) + h);
            }
            let total_height = offsets.last().copied().unwrap_or(0.0);
            egui::ScrollArea::horizontal()
                .id_salt(format!("adb_diff_{}", diff.dest))
                .auto_shrink([false, false])
                .min_scrolled_height(total_height)
                .max_height(total_height)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .show(ui, |ui| {
                    ui.set_width(total_width);
                    ui.set_height(total_height);
                    let top = ui.cursor().top();
                    let clip = ui.clip_rect();
                    let (first, last) = adb_visible_range(
                        &offsets,
                        clip.min.y - top - 400.0,
                        clip.max.y - top + 400.0,
                    );
                    if first > 0 {
                        ui.allocate_space(egui::vec2(total_width, offsets[first]));
                    }
                    // Stable widget ids per entry as the
                    // rendered window slides (like show_rows).
                    ui.skip_ahead_auto_ids(first);
                    for row in first..last {
                        // Natural height: wrapped tokens are
                        // never clipped to the estimate.
                        let entry = &diff.entries[shown[row]];
                        self.merge_adb_entry_row(ui, entry, diff.vanilla_found, labels, &columns);
                    }
                    if last < shown.len() {
                        ui.allocate_space(egui::vec2(total_width, total_height - offsets[last]));
                    }
                });
            self.merge_adb_deletions_ui(ui, diff, labels);
        });
    }

    /// Every deletion/absence for this file, each with its
    /// reason and merged outcome — never silently hidden.
    /// Flattened like the entry list: full content height,
    /// page scrolls as a whole, only lines near the page
    /// viewport render.
    fn merge_adb_deletions_ui(&self, ui: &mut egui::Ui, diff: &mm::AdbFileDiff, labels: &[String]) {
        if diff.deletions.is_empty() || self.merge.adb_hide_deletions {
            return;
        }
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(format!(
                "Deletions & absences ({}) \u{2014} every one, with its reason:",
                diff.deletions.len()
            ))
            .strong()
            .size(14.0)
            .color(CFG_RED),
        );
        let width = ui.available_width();
        let heights: Vec<f32> = diff
            .deletions
            .iter()
            .map(|d| adb_deletion_height(d.title.chars().count() + 140, width))
            .collect();
        let mut offsets = Vec::with_capacity(heights.len() + 1);
        offsets.push(0.0f32);
        for h in &heights {
            offsets.push(offsets.last().copied().unwrap_or(0.0) + h);
        }
        let total_height = offsets.last().copied().unwrap_or(0.0);
        let top = ui.cursor().top();
        let clip = ui.clip_rect();
        let (first, last) =
            adb_visible_range(&offsets, clip.min.y - top - 400.0, clip.max.y - top + 400.0);
        ui.allocate_ui_with_layout(
            egui::vec2(width, total_height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                if first > 0 {
                    ui.allocate_space(egui::vec2(width, offsets[first]));
                }
                ui.skip_ahead_auto_ids(first);
                for deletion in &diff.deletions[first..last] {
                    let text = deletion.describe(|mi| {
                        labels
                            .get(mi)
                            .cloned()
                            .unwrap_or_else(|| format!("mod {mi}"))
                    });
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("\u{2715} {text}"))
                                .size(13.0)
                                .color(if deletion.merged_deleted {
                                    CFG_RED
                                } else {
                                    WARNING
                                }),
                        )
                        .wrap_mode(egui::TextWrapMode::Wrap),
                    );
                }
                if last < diff.deletions.len() {
                    ui.allocate_space(egui::vec2(width, total_height - offsets[last]));
                }
            },
        );
    }

    fn merge_adb_entry_row(
        &mut self,
        ui: &mut egui::Ui,
        entry: &mm::AdbEntryDiff,
        vanilla_found: bool,
        labels: &[String],
        columns: &[AdbColumn],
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
            if entry
                .sides
                .iter()
                .any(|side| side.change == AdbChange::Removed)
            {
                cfg_badge(ui, "deletion", CFG_RED);
            } else if columns.iter().any(|column| {
                column
                    .mod_index
                    .is_some_and(|mi| !entry.sides.iter().any(|side| side.mod_index == mi))
            }) {
                cfg_badge(ui, "absent in a mod", WARNING);
            }
            ui.label(
                egui::RichText::new(&entry.title)
                    .strong()
                    .color(ACCENT)
                    .monospace()
                    .size(14.0),
            );
        });
        let vanilla_tokens: Vec<&str> = entry
            .vanilla
            .as_deref()
            .map(|v| v.split(" · ").collect())
            .unwrap_or_default();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = ADB_COL_GAP;
            for column in columns {
                // Selected side gets a green tint + stroke so
                // the current pick reads at a glance.
                let selected = column.mod_index.is_some_and(|mi| {
                    choice == Some(Choice::Mod(mi))
                        || (choice.is_none() && entry.status == AdbEntryStatus::AutoTaken(mi))
                });
                let (fill, stroke) = if selected {
                    (
                        egui::Color32::from_rgba_unmultiplied(80, 220, 120, 22),
                        egui::Stroke::new(1.0, SUCCESS),
                    )
                } else {
                    (
                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 8),
                        egui::Stroke::NONE,
                    )
                };
                egui::Frame::new()
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        // Frame content inherits the
                        // horizontal_top layout: without a
                        // vertical child, wrap mode is Extend
                        // (token job max_width = infinity, one
                        // clipped line) and header/radio/tokens
                        // lay out in a single row.
                        ui.vertical(|ui| {
                            ui.set_width(column.width - 16.0);
                            ui.set_max_width(column.width - 16.0);
                            self.merge_adb_cell(
                                ui,
                                entry,
                                vanilla_found,
                                labels,
                                column,
                                &vanilla_tokens,
                                choice.as_ref(),
                            );
                        });
                    });
            }
        });
        ui.separator();
    }

    /// One cell of the `.adb` side-by-side row: vanilla or
    /// one mod's side of the entry.
    #[allow(
        clippy::too_many_arguments,
        reason = "cell rendering needs the whole row context"
    )]
    fn merge_adb_cell(
        &mut self,
        ui: &mut egui::Ui,
        entry: &mm::AdbEntryDiff,
        vanilla_found: bool,
        labels: &[String],
        column: &AdbColumn,
        vanilla_tokens: &[&str],
        choice: Option<&Choice>,
    ) {
        let Some(mi) = column.mod_index else {
            // Vanilla column.
            ui.label(
                egui::RichText::new(if vanilla_found {
                    "Vanilla (base game)"
                } else {
                    "Vanilla — not found"
                })
                .strong()
                .size(14.0)
                .color(MUTED),
            );
            match &entry.vanilla {
                Some(summary) => {
                    // Every vanilla token is "shared", so the
                    // whole column renders muted.
                    let own: Vec<&str> = summary.split(" · ").collect();
                    ui.add(
                        egui::Label::new(adb_token_job(summary, &own, false, column.width))
                            .wrap_mode(egui::TextWrapMode::Wrap),
                    );
                }
                None => muted_label(
                    ui,
                    if vanilla_found {
                        "(not in vanilla \u{2014} added by mod(s))"
                    } else {
                        "(no vanilla copy)"
                    },
                ),
            }
            return;
        };
        let label = labels.get(mi).map_or("?", String::as_str);
        let side = entry.sides.iter().find(|side| side.mod_index == mi);
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(label).strong().size(14.0).color(TEXT));
            match side {
                Some(side) => {
                    let color = match side.change {
                        AdbChange::Unchanged => MUTED,
                        AdbChange::Changed | AdbChange::Added => SUCCESS,
                        AdbChange::Removed => CFG_RED,
                        AdbChange::Unknown => WARNING,
                    };
                    cfg_badge(ui, side.change.label(), color);
                }
                None => cfg_badge(ui, "absent", WARNING),
            }
        });
        let Some(side) = side else {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(adb_absent_note(label))
                        .size(13.0)
                        .color(WARNING),
                )
                .wrap_mode(egui::TextWrapMode::Wrap),
            );
            return;
        };
        let selected = choice == Some(&Choice::Mod(mi))
            || (choice.is_none() && entry.status == AdbEntryStatus::AutoTaken(mi));
        if ui
            .radio(selected, egui::RichText::new("Keep").size(14.0))
            .clicked()
        {
            self.merge
                .mod_choices
                .insert(entry.key.clone(), Choice::Mod(mi));
        }
        if side.change == AdbChange::Unchanged {
            // Collapsed: repeating the vanilla tokens in
            // every unchanged column was the squish. The
            // vanilla column already shows them.
            muted_label(ui, "= same as vanilla");
            return;
        }
        if side.change == AdbChange::Removed {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(adb_removed_note(label))
                        .size(13.0)
                        .strong()
                        .color(CFG_RED),
                )
                .wrap_mode(egui::TextWrapMode::Wrap),
            );
        }
        ui.add(
            egui::Label::new(adb_token_job(
                &side.summary,
                vanilla_tokens,
                side.change == AdbChange::Removed,
                column.width,
            ))
            .wrap_mode(egui::TextWrapMode::Wrap),
        );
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

#[cfg(test)]
mod tests {
    use super::*;
    use modforge_core::mod_merge::{AdbEntryDiff, AdbFileDiff, AdbSide, ConflictKey};

    fn entry(sides: Vec<(usize, AdbChange, &str)>) -> AdbEntryDiff {
        AdbEntryDiff {
            key: ConflictKey::Adb("test".into()),
            title: "fragment".into(),
            status: AdbEntryStatus::Conflict,
            vanilla: Some("guid=abc · speed=1".into()),
            sides: sides
                .into_iter()
                .map(|(mod_index, change, summary)| AdbSide {
                    mod_index,
                    summary: summary.into(),
                    change,
                })
                .collect(),
        }
    }

    fn diff(entries: Vec<AdbEntryDiff>) -> AdbFileDiff {
        AdbFileDiff {
            dest: "Animations/Mannequin/ADB/test.adb".into(),
            vanilla_found: true,
            entries,
            deletions: Vec::new(),
            agreed: 0,
            identical_to_vanilla: false,
        }
    }

    #[test]
    fn adb_columns_skip_absent_and_narrow_unchanged() {
        // Mod 0 changed, mod 1 identical to vanilla, mod 2
        // does not ship the file at all.
        let d = diff(vec![entry(vec![
            (0, AdbChange::Changed, "guid=abc · speed=2"),
            (1, AdbChange::Unchanged, "guid=abc · speed=1"),
        ])]);
        let columns = adb_columns(&d, 3);
        assert_eq!(columns.len(), 3, "vanilla + 2 present mods, absent skipped");
        assert_eq!(columns[0].mod_index, None);
        assert_eq!(columns[0].width, ADB_COL_W);
        assert_eq!(columns[1].width, ADB_COL_W);
        assert_eq!(columns[2].width, ADB_COL_NARROW_W);
    }

    #[test]
    fn adb_entry_height_grows_with_summary() {
        let short = entry(vec![(0, AdbChange::Changed, "speed=2")]);
        let long_summary = "token=value \u{b7} ".repeat(40);
        let long = entry(vec![(0, AdbChange::Changed, &long_summary)]);
        let columns = adb_columns(&diff(vec![short.clone()]), 1);
        let labels = vec!["mod_a".to_owned()];
        // Fake exact galley: 19px per wrapped token line.
        let mut token_height =
            |summary: &str, width: f32| adb_wrapped_lines(summary, width - 20.0, 7.9) as f32 * 19.0;
        let short_h = adb_entry_height(&short, &columns, &labels, &mut token_height);
        let long_h = adb_entry_height(&long, &columns, &labels, &mut token_height);
        assert!(long_h > short_h + 100.0, "long {long_h} vs short {short_h}");
        assert!(short_h >= 118.0);
        // Removed side adds the explicit deletion note line.
        let removed = entry(vec![(0, AdbChange::Removed, "(absent)")]);
        let changed = entry(vec![(0, AdbChange::Changed, "(absent)")]);
        assert!(
            adb_entry_height(&removed, &columns, &labels, &mut token_height)
                > adb_entry_height(&changed, &columns, &labels, &mut token_height)
        );
        // Absent side (column exists, no side) still gets
        // height for its explicit absence note.
        let absent = entry(vec![]);
        assert!(adb_entry_height(&absent, &columns, &labels, &mut token_height) >= 118.0);
    }

    #[test]
    fn adb_visible_range_flattened() {
        // 10 rows of 100px.
        let offsets: Vec<f32> = (0..=10).map(|i| i as f32 * 100.0).collect();
        assert_eq!(adb_visible_range(&offsets, 0.0, 250.0), (0, 3));
        assert_eq!(adb_visible_range(&offsets, 250.0, 550.0), (2, 6));
        // Scrolled past the end / before the start.
        assert_eq!(adb_visible_range(&offsets, 2000.0, 2400.0), (10, 10));
        assert_eq!(adb_visible_range(&offsets, -800.0, -100.0), (0, 0));
        // Empty list.
        assert_eq!(adb_visible_range(&[0.0], 0.0, 100.0), (0, 0));
    }

    #[test]
    fn adb_deletion_height_wraps() {
        assert!(adb_deletion_height(200, 400.0) > adb_deletion_height(20, 400.0));
        assert!(adb_deletion_height(200, 800.0) < adb_deletion_height(200, 400.0));
        assert!(adb_deletion_height(0, 400.0) >= 25.0);
    }
}
