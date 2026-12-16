//! merge page.

use super::{header, muted_label, pick_folder, vscroll, App, JobMsg, MergeState, PathBuf, WARNING};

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

    pub(super) fn merge_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_merge"));
        muted_label(ui, "Merge several .pak files into one. Identical duplicates merge automatically; entries with different content are conflicts you resolve by picking the winning source.");
        ui.horizontal(|ui| {
            if ui.button("Add paks…").clicked() {
                if let Some(files) = rfd::FileDialog::new()
                    .add_filter("Pak", &["pak", "zip"])
                    .pick_files()
                {
                    self.merge_add_sources(files);
                }
            }
            if ui.button("Add folder…").clicked() {
                if let Some(dir) = pick_folder() {
                    // Recursive walk can be slow on big/network
                    // folders: scan on a worker, not in the frame.
                    self.spawn_job("ui_loading", move |tx| {
                        let mut files = Vec::new();
                        modforge_core::pak::collect_files(&dir, &mut files);
                        files.retain(|f| {
                            f.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak"))
                        });
                        files.sort();
                        let _ = tx.send(JobMsg::MergeSourcesFound(files));
                    });
                }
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
            if ui.button("Save as…").clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("Pak", &["pak"])
                    .set_file_name("merged.pak")
                    .save_file()
                {
                    self.merge.output = f.display().to_string();
                }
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
