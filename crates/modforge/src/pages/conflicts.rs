//! conflicts page.

use super::{card, mods_dir, muted_small, page_header, vscroll, App, JobMsg, Modal, PathBuf};

impl App {
    // ── Conflicts ─────────────────────────────────────────────────────────

    pub(super) fn conflicts_page(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            &self.t("ui_conflicts"),
            "Scan mods for shared paks, items and files.",
        );
        ui.horizontal(|ui| {
            let lookup_label = self.t("ui_conflicts_lookup_names");
            ui.checkbox(&mut self.conflict_prefs.lookup_workshop_names, lookup_label);
            if ui
                .add_enabled(
                    self.busy.is_none(),
                    egui::Button::new(self.t("ui_conflicts_scan")),
                )
                .clicked()
            {
                self.start_conflict_scan();
            }
            let has_scan = self.conflict_scan.is_some();
            if ui
                .add_enabled(
                    has_scan,
                    egui::Button::new(self.t("ui_conflicts_whitelist")),
                )
                .clicked()
            {
                let mut labels: Vec<String> = self
                    .conflict_scan
                    .iter()
                    .flat_map(|s| s.mod_labels.iter())
                    .chain(&self.conflict_prefs.whitelist)
                    .cloned()
                    .collect();
                labels.sort();
                labels.dedup();
                let entries = labels
                    .into_iter()
                    .map(|l| {
                        let selected = self.conflict_prefs.whitelist.contains(&l);
                        (l, selected)
                    })
                    .collect();
                self.modal = Some(Modal::Whitelist { entries });
            }
            if ui
                .add_enabled(has_scan, egui::Button::new(self.t("ui_conflicts_export")))
                .clicked()
            {
                self.export_conflict_report();
            }
        });
        ui.add_space(10.0);
        if let Some(report) = &self.conflict_report {
            ui.horizontal(|ui| {
                for (label, value) in [
                    (self.t("ui_conflicts_mods"), report.mods_scanned.to_string()),
                    (
                        self.t("ui_conflicts_found"),
                        format!("{} / {}", report.conflicting_mods, report.conflicting_files),
                    ),
                    (
                        self.t("ui_conflicts_hidden"),
                        report.hidden_files.to_string(),
                    ),
                ] {
                    card(ui, "", |ui| {
                        muted_small(ui, label);
                        ui.label(egui::RichText::new(value).size(22.0).strong());
                    });
                }
            });
        }
        card(ui, "", |ui| {
            vscroll("merge_preview", self.page_list_height(300.0)).show(ui, |ui| {
                ui.label(
                    egui::RichText::new(&self.conflict_text)
                        .monospace()
                        .size(12.0),
                );
            });
        });
    }

    pub(super) fn start_conflict_scan(&mut self) {
        if self.busy.is_some() {
            return;
        }
        let config_dir = self.forge().config_dir.clone();
        let Some(game_dir) = self.game_dir_or_warn() else {
            return;
        };
        let _ = self
            .conflict_prefs
            .save(&config_dir.join("conflict-checker.properties"));
        let lookup = self.conflict_prefs.lookup_workshop_names;
        let titles_path = config_dir.join("workshop-titles.properties");
        self.spawn_job("ui_conflicts_scanning", move |tx| {
            let game = PathBuf::from(&game_dir);
            let mut roots = vec![(mods_dir(&game_dir), modforge_core::conflicts::Source::Local)];
            if let Some(ws) = modforge_core::conflicts::workshop_dir(&game) {
                roots.push((ws, modforge_core::conflicts::Source::Workshop));
            }
            let titles = std::sync::Mutex::new(if lookup {
                modforge_core::conflicts::WorkshopTitles::with_http(titles_path)
            } else {
                modforge_core::conflicts::WorkshopTitles::load(titles_path)
            });
            let resolver =
                |source: modforge_core::conflicts::Source, folder: &str, dir: &std::path::Path| {
                    if let Some(name) = modforge_core::conflicts::manifest_name(dir) {
                        return name;
                    }
                    if source == modforge_core::conflicts::Source::Workshop {
                        if let Ok(mut t) = titles.lock()
                            && let Some(title) = t.title(folder)
                        {
                            return title;
                        }
                        return format!("Workshop {folder}");
                    }
                    folder.to_owned()
                };
            let scan = modforge_core::conflicts::scan(&roots, &resolver);
            if let Ok(mut t) = titles.lock() {
                t.flush();
            }
            let _ = tx.send(JobMsg::ConflictScan(Box::new(scan)));
        });
    }

    pub(super) fn export_conflict_report(&mut self) {
        let Some(report) = &self.conflict_report else {
            return;
        };
        let stamp =
            modforge_core::util::timestamp(modforge_core::util::TimestampPrecision::Seconds);
        let default_name = format!("KCD2_Conflicts_{stamp}.txt");
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("Text", &["txt"])
            .save_file()
        {
            let text = modforge_core::conflicts::report_now(report);
            match std::fs::write(&path, text) {
                Ok(()) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.success_key("ui_conflicts_exported", &[&name]);
                }
                Err(e) => self.error(e.to_string()),
            }
        }
    }
}
