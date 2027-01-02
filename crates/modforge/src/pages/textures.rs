//! textures page.

use super::{
    card, dropped_files, page_header, path_edit_row, section_label, vscroll, App, JobMsg, PathBuf,
    PathPick,
};

impl App {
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
                ui.selectable_value(
                    &mut self.kcd.format,
                    modforge_core::image::KcdRasterFormat::Tga,
                    "TGA",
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
                PathPick::File(
                    "PNG/TGA/TIFF/JPEG",
                    &["png", "tga", "tif", "tiff", "jpg", "jpeg"],
                )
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
            } else if self.kcd.format == modforge_core::image::KcdRasterFormat::Tga {
                PathPick::Save("TGA", &["tga"])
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
            let lang = self.ui_language();
            let kcd_labels = [
                crate::app::tr_of(
                    self.ui.as_ref(),
                    lang,
                    if self.kcd.direction == modforge_core::image::KcdDirection::Importer {
                        "ui_kcd_save_combined"
                    } else {
                        "ui_kcd_save_raw"
                    },
                ),
                crate::app::tr_of(self.ui.as_ref(), lang, "ui_kcd_separate_gloss"),
                crate::app::tr_of(self.ui.as_ref(), lang, "ui_kcd_delete_source"),
                crate::app::tr_of(self.ui.as_ref(), lang, "ui_kcd_recursive"),
                crate::app::tr_of(self.ui.as_ref(), lang, "ui_kcd_remember_paths"),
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
                ui.checkbox(flag, text.as_ref());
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
                    modforge_core::image::KcdRasterFormat::Tga => {
                        modforge_core::tex::convert::ImageFormat::Tga
                    }
                    modforge_core::image::KcdRasterFormat::Tiff => {
                        modforge_core::tex::convert::ImageFormat::Tiff
                    }
                },
                ..Default::default()
            };
            // One core dispatch; this only formats the log.
            // Batch failures keep their per-file lines (the old
            // GUI dispatch dropped them on any failure).
            let result: Result<Vec<String>, String> = match modforge_core::tex::run(
                prefs.direction,
                &input,
                Some(output),
                &mut opts,
                prefs.recursive,
            ) {
                Ok(modforge_core::tex::TexOutcome::Batch(results)) => {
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
                        log.extend(lines);
                        Err(format!("{failed} file(s) failed"))
                    } else {
                        Ok(lines)
                    }
                }
                Ok(modforge_core::tex::TexOutcome::Single(written)) => Ok(written
                    .iter()
                    .map(|p| format!("wrote {}", p.display()))
                    .collect()),
                Err(e) => Err(e.to_string()),
            };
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
