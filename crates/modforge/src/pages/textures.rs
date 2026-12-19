//! textures page.

use super::{
    card, dropped_files, page_header, path_edit_row, section_label, vscroll, App, JobMsg, PathBuf,
    PathPick,
};

impl App {
    // ── Image convert ─────────────────────────────────────────────────────

    // ── KCD converter ─────────────────────────────────────────────────────

    pub(super) fn kcd_page(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            &self.t("ui_kcd_title"),
            "Convert textures between DDS and editable images.",
        );
        if let Some(first) = dropped_files(ui).first() {
            self.kcd.input = first.display().to_string();
        }
        card(ui, "", |ui| {
            // Exporter (split DDS -> TIFF/PNG) / Importer (reverse), and
            // the image format toggle that applies to both directions.
            let exporter_label = self.t("ui_kcd_exporter");
            let importer_label = self.t("ui_kcd_importer");
            ui.horizontal(|ui| {
                ui.selectable_value(
                    &mut self.kcd.direction,
                    modforge_core::image::KcdDirection::Exporter,
                    exporter_label,
                );
                ui.selectable_value(
                    &mut self.kcd.direction,
                    modforge_core::image::KcdDirection::Importer,
                    importer_label,
                );
                ui.separator();
                ui.selectable_value(
                    &mut self.kcd.format,
                    modforge_core::image::KcdRasterFormat::Tiff,
                    "TIFF",
                );
                ui.selectable_value(
                    &mut self.kcd.format,
                    modforge_core::image::KcdRasterFormat::Png,
                    "PNG",
                );
            });
            ui.add_space(8.0);
            let (file_label, folder_label) = (self.t("ui_kcd_file"), self.t("ui_kcd_folder"));
            ui.label(self.t(
                if self.kcd.direction == modforge_core::image::KcdDirection::Importer {
                    "ui_kcd_input_import_label"
                } else {
                    "ui_kcd_input_label"
                },
            ));
            let input_pick = if self.kcd.direction == modforge_core::image::KcdDirection::Importer {
                PathPick::File("TIFF/PNG", &["tif", "tiff", "png"])
            } else {
                PathPick::File("DDS", &["dds"])
            };
            path_edit_row(
                ui,
                None,
                &mut self.kcd.input,
                520.0,
                &[(&file_label, input_pick), (&folder_label, PathPick::Folder)],
            );
            ui.add_space(8.0);
            ui.label(self.t(
                if self.kcd.direction == modforge_core::image::KcdDirection::Importer {
                    "ui_kcd_output_import_label"
                } else {
                    "ui_kcd_output_label"
                },
            ));
            let output_pick = if self.kcd.direction == modforge_core::image::KcdDirection::Importer
            {
                PathPick::Save("DDS", &["dds"])
            } else if self.kcd.format == modforge_core::image::KcdRasterFormat::Png {
                PathPick::Save("PNG", &["png"])
            } else {
                PathPick::Save("TIFF", &["tif", "tiff"])
            };
            path_edit_row(
                ui,
                None,
                &mut self.kcd.output,
                520.0,
                &[
                    (&file_label, output_pick),
                    (&folder_label, PathPick::Folder),
                ],
            );
            ui.add_space(10.0);
            section_label(ui, self.t("ui_kcd_options"));
            let kcd_labels = [
                self.t(
                    if self.kcd.direction == modforge_core::image::KcdDirection::Importer {
                        "ui_kcd_save_combined"
                    } else {
                        "ui_kcd_save_raw"
                    },
                ),
                self.t("ui_kcd_separate_gloss"),
                self.t("ui_kcd_delete_source"),
                self.t("ui_kcd_recursive"),
                self.t("ui_kcd_remember_paths"),
            ];
            for (flag, text) in [
                &mut self.kcd.save_raw,
                &mut self.kcd.separate_gloss,
                &mut self.kcd.delete_source,
                &mut self.kcd.recursive,
                &mut self.kcd.remember_paths,
            ]
            .into_iter()
            .zip(&kcd_labels)
            {
                ui.checkbox(flag, text);
            }
        });
        if ui
            .add_enabled(
                self.busy.is_none(),
                egui::Button::new(self.t("ui_kcd_convert")),
            )
            .clicked()
        {
            self.run_kcd_convert();
        }
        ui.add_space(10.0);
        card(ui, &self.t("ui_kcd_log"), |ui| {
            vscroll("kcd_log", 240.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for line in &self.kcd_log {
                        ui.label(egui::RichText::new(line).monospace().size(12.0));
                    }
                });
        });
    }

    pub(super) fn run_kcd_convert(&mut self) {
        if self.busy.is_some() {
            return;
        }
        let prefs_path = self.forge().config_dir.join("kcd-converter.properties");
        let _ = self.kcd.save(&prefs_path);
        if self.kcd.input.trim().is_empty() || self.kcd.output.trim().is_empty() {
            self.warn_key("ui_kcd_missing_paths", &[]);
            return;
        }
        let prefs = self.kcd.clone();
        self.kcd_log.clear();
        let texts = (
            self.t("ui_kcd_log_starting"),
            self.tf("ui_kcd_log_input", &[&prefs.input]),
            self.tf("ui_kcd_log_output", &[&prefs.output]),
            self.t("ui_kcd_log_done"),
        );
        self.spawn_job("ui_loading", move |tx| {
            let mut log = vec![texts.0, texts.1, texts.2];
            let input = PathBuf::from(&prefs.input);
            let output = PathBuf::from(&prefs.output);
            let mut opts = modforge_core::tex::convert::Options {
                save_raw_dds: prefs.save_raw,
                separate_gloss: prefs.separate_gloss,
                delete_sources: prefs.delete_source,
                format: match prefs.format {
                    modforge_core::image::KcdRasterFormat::Png => {
                        modforge_core::tex::convert::ImageFormat::Png
                    }
                    modforge_core::image::KcdRasterFormat::Tiff => {
                        modforge_core::tex::convert::ImageFormat::Tiff
                    }
                },
                ..Default::default()
            };
            let result: Result<Vec<String>, modforge_core::error::Error> = (|| {
                if input.is_dir() {
                    let results = if prefs.direction == modforge_core::image::KcdDirection::Importer
                    {
                        modforge_core::tex::convert::import_batch(
                            &input,
                            Some(&output),
                            &opts,
                            prefs.recursive,
                        )
                    } else {
                        modforge_core::tex::convert::batch(
                            &input,
                            Some(&output),
                            &opts,
                            prefs.recursive,
                        )
                    }?;
                    let mut lines = Vec::new();
                    let mut failed = 0;
                    for (file, r) in &results {
                        match r {
                            Ok(_) => lines.push(format!("ok    {}", file.display())),
                            Err(e) => {
                                failed += 1;
                                lines.push(format!("FAIL  {}: {e}", file.display()));
                            }
                        }
                    }
                    if failed > 0 {
                        return Err(modforge_core::error::Error::msg(format!(
                            "{failed} file(s) failed"
                        )));
                    }
                    Ok(lines)
                } else if input.is_file() {
                    let out_ext = output
                        .extension()
                        .map(|e| e.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    let single_file =
                        if prefs.direction == modforge_core::image::KcdDirection::Importer {
                            out_ext == "dds"
                        } else {
                            out_ext == "tif" || out_ext == "tiff" || out_ext == "png"
                        };
                    opts.output = if single_file {
                        modforge_core::tex::convert::Output::File(output)
                    } else {
                        modforge_core::tex::convert::Output::Dir(output)
                    };
                    let written = if prefs.direction == modforge_core::image::KcdDirection::Importer
                    {
                        modforge_core::tex::convert::import(&input, &opts)
                    } else {
                        modforge_core::tex::convert::convert(&input, &opts)
                    }?;
                    Ok(written
                        .iter()
                        .map(|p| format!("wrote {}", p.display()))
                        .collect())
                } else {
                    Err(modforge_core::error::Error::msg(format!(
                        "Input path is not a file or a directory: {}",
                        prefs.input
                    )))
                }
            })();
            let outcome = match result {
                Ok(lines) => {
                    log.extend(lines);
                    log.push(texts.3);
                    Ok(log)
                }
                Err(e) => {
                    log.push(format!("ERROR: {e}"));
                    Err(log)
                }
            };
            let _ = tx.send(JobMsg::KcdDone(outcome));
        });
    }
}
