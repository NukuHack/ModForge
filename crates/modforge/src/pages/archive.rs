//! archive page.

use super::{
    card, header, muted_label, open_in_file_manager, pick_file, pick_folder, App, ArchiveMode,
    ArchiveState, JobMsg, PathBuf, PathPick,
};

impl App {
    // ── Archive ───────────────────────────────────────────────────────────

    pub(super) fn archive_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_archive_title"));
        muted_label(ui, self.t("ui_archive_description"));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            for (mode, label) in [
                (
                    ArchiveMode::Decompress,
                    self.t("ui_archive_mode_decompress"),
                ),
                (ArchiveMode::Compress, self.t("ui_archive_mode_compress")),
            ] {
                if ui
                    .selectable_label(self.archive.mode == mode, label)
                    .clicked()
                    && self.archive.mode != mode
                {
                    self.archive = ArchiveState {
                        mode,
                        ..Default::default()
                    };
                }
            }
        });
        ui.add_space(10.0);
        let compress = self.archive.mode == ArchiveMode::Compress;
        card(ui, "", |ui| {
            ui.label(if compress {
                self.t("ui_archive_input_hint_compress")
            } else {
                self.t("ui_archive_input_hint_decompress")
            });
            ui.horizontal(|ui| {
                ui.monospace(&self.archive.input);
                if ui.button(self.t("ui_browse")).clicked() {
                    if compress {
                        if let Some(p) = pick_folder() {
                            self.archive.input = p.display().to_string();
                        }
                    } else if let Some(p) = pick_file("Archive", &["pak", "zip"]) {
                        if modforge_core::pak::is_zip_like(&p) {
                            self.archive.input = p.display().to_string();
                        } else {
                            self.warn_key("ui_archive_not_archive", &[&p.display().to_string()]);
                        }
                    }
                }
            });
            ui.add_space(10.0);
            ui.label(if compress {
                self.t("ui_archive_output_hint_compress")
            } else {
                self.t("ui_archive_output_hint_decompress")
            });
            ui.horizontal(|ui| {
                ui.monospace(&self.archive.output);
                if ui.button(self.t("ui_browse")).clicked() {
                    if compress {
                        if let Some(p) = PathPick::Save("PAK", &["pak", "zip"]).run() {
                            let mut path = p.display().to_string();
                            let lo = path.to_lowercase();
                            if !modforge_core::util::ends_with_ignore_case(&lo, ".pak")
                                && !modforge_core::util::ends_with_ignore_case(&lo, ".zip")
                            {
                                path.push_str(".pak");
                            }
                            self.archive.output = path;
                        }
                    } else if let Some(p) = pick_folder() {
                        self.archive.output = p.display().to_string();
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            let ready = !self.archive.input.is_empty() && !self.archive.output.is_empty();
            if ui
                .add_enabled(
                    ready && self.busy.is_none(),
                    egui::Button::new(self.t("ui_go")),
                )
                .clicked()
            {
                self.run_archive();
            }
            if let Some(out) = &self.archive.done_output {
                if ui.button(self.t("ui_open_folder")).clicked() {
                    let dir: std::borrow::Cow<'_, std::path::Path> = if out.is_dir() {
                        out.as_path().into()
                    } else {
                        out.parent()
                            .map(|p| p.to_path_buf())
                            .unwrap_or_default()
                            .into()
                    };
                    open_in_file_manager(&dir);
                }
            }
            if ui.button(self.t("ui_back")).clicked() {
                self.navigate_back();
            }
        });
    }

    pub(super) fn run_archive(&mut self) {
        if self.busy.is_some() {
            return;
        }
        let state = self.archive.clone();
        self.archive.done_output = Some(PathBuf::from(&state.output));
        let success_text = self.tf(
            "ui_archive_success",
            &[match state.mode {
                ArchiveMode::Compress => "Compress",
                ArchiveMode::Decompress => "Decompress",
            }],
        );
        let fail_text = format!(
            "{}\n{}",
            self.t("ui_archive_failed"),
            self.t("ui_archive_failed_reason")
        );
        self.spawn_job("ui_loading", move |tx| {
            let input = PathBuf::from(&state.input);
            let output = PathBuf::from(&state.output);
            let result = match state.mode {
                ArchiveMode::Compress => modforge_core::pak::pack_folder(&input, &output, |_| true),
                ArchiveMode::Decompress => {
                    modforge_core::pak::unpack_archive(&input, &output, |_| true, true).map(|_| ())
                }
            };
            let outcome = match result {
                Ok(()) => Ok(format!(
                    "{success_text}\n{}\n→ {}",
                    state.input, state.output
                )),
                Err(e) => Err(modforge_core::error::Error::msg(format!(
                    "{fail_text}\n{e}"
                ))),
            };
            let _ = tx.send(JobMsg::ArchiveDone(outcome));
        });
    }
}
