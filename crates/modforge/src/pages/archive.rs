//! archive page.

use super::{
    card, open_in_file_manager, page_header, pick_file, pick_folder, App, ArchiveMode,
    ArchiveState, JobMsg, PathBuf, PathPick, MUTED, SURFACE,
};
use modforge_core::archive::RepackChoice;

impl App {
    // ── Archive ───────────────────────────────────────────────────────────

    pub(super) fn archive_page(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            &self.t("ui_archive_title"),
            &self.t("ui_archive_description"),
        );
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            for (mode, label) in [
                (
                    ArchiveMode::Decompress,
                    self.t("ui_archive_mode_decompress"),
                ),
                (ArchiveMode::Compress, self.t("ui_archive_mode_compress")),
                (ArchiveMode::Repack, self.t("ui_archive_mode_repack")),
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
        if self.archive.mode == ArchiveMode::Repack {
            self.repack_page(ui);
            return;
        }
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
                            if !modforge_core::util::ends_with_ignore_case(&path, ".pak")
                                && !modforge_core::util::ends_with_ignore_case(&path, ".zip")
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
            self.archive_done_buttons(ui);
        });
    }

    /// Open-folder (once something finished) + Back row,
    /// shared by all three archive modes.
    fn archive_done_buttons(&mut self, ui: &mut egui::Ui) {
        if let Some(out) = &self.archive.done_output
            && ui.button(self.t("ui_open_folder")).clicked()
        {
            let dir: std::borrow::Cow<'_, std::path::Path> = if out.is_dir() {
                out.as_path().into()
            } else {
                out.parent()
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_default()
                    .into()
            };
            open_in_file_manager(&dir);
        }
        if ui.button(self.t("ui_back")).clicked() {
            self.navigate_back();
        }
    }

    // ── Re-pack ─────────────────────────────────────────────────────────

    fn repack_page(&mut self, ui: &mut egui::Ui) {
        card(ui, "", |ui| {
            ui.label(self.t("ui_archive_input_hint_repack"));
            ui.horizontal(|ui| {
                ui.monospace(&self.archive.input);
                if ui.button(self.t("ui_browse")).clicked()
                    && let Some(p) =
                        pick_file("Archive", &["pak", "zip", "7z", "rar", "tar", "gz", "tgz"])
                {
                    match modforge_core::archive::repack_plan(&p) {
                        Ok(plan) => {
                            self.archive.input = p.display().to_string();
                            self.archive.repack_plan = Some(plan);
                            self.archive.done_output = None;
                        }
                        Err(e) => self.warn(e.to_string()),
                    }
                }
            });
            if let Some(plan) = &self.archive.repack_plan {
                ui.add_space(10.0);
                ui.label(self.tf(
                    "ui_archive_output_hint_repack",
                    &[&plan.output.display().to_string()],
                ));
                if plan.needs_choice {
                    ui.label(self.t("ui_archive_repack_will_ask"));
                }
            }
        });
        ui.horizontal(|ui| {
            let ready = self.archive.repack_plan.is_some();
            if ui
                .add_enabled(
                    ready && self.busy.is_none(),
                    egui::Button::new(self.t("ui_go")),
                )
                .clicked()
            {
                self.start_repack();
            }
            self.archive_done_buttons(ui);
        });
        self.repack_choice_popup(ui.ctx());
    }

    /// Go on the re-pack tab: re-resolve the plan (the
    /// output may have appeared since the input was picked),
    /// then either ask the output-exists question in a popup
    /// or run straight away.
    fn start_repack(&mut self) {
        let input = PathBuf::from(&self.archive.input);
        match modforge_core::archive::repack_plan(&input) {
            Ok(plan) => {
                let needs_choice = plan.needs_choice;
                self.archive.repack_plan = Some(plan);
                if needs_choice {
                    self.archive.repack_choice_open = true;
                } else {
                    self.run_repack(None);
                }
            }
            Err(e) => self.warn(e.to_string()),
        }
    }

    /// The output-exists popup: rename the existing output
    /// to `<name>.pak.bak` and write the new pak, replace it
    /// in place, or write `<stem>_repacked.pak` instead.
    /// For a `.pak` input the existing output is the input
    /// itself, so the same three choices cover it. A choice
    /// whose target already exists is disabled rather than
    /// overwriting anything unasked.
    fn repack_choice_popup(&mut self, ctx: &egui::Context) {
        if !self.archive.repack_choice_open {
            return;
        }
        let Some(plan) = self.archive.repack_plan.clone() else {
            self.archive.repack_choice_open = false;
            return;
        };
        let mut chosen: Option<RepackChoice> = None;
        let mut cancelled = false;
        egui::Window::new("repack_choice")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .frame(
                egui::Frame::new()
                    .fill(SURFACE)
                    .corner_radius(10.0)
                    .inner_margin(egui::Margin::same(18))
                    .stroke(egui::Stroke::new(1.0, MUTED)),
            )
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.heading(self.t("ui_archive_repack_choice_title"));
                ui.add_space(8.0);
                ui.label(self.tf(
                    "ui_archive_repack_choice_body",
                    &[&plan.output.display().to_string()],
                ));
                ui.add_space(12.0);
                // Button labels carry file names only (the
                // body above gives the full path; a long path
                // would blow out the popup width).
                let file_name = |path: &std::path::Path| {
                    path.file_name().map_or_else(
                        || path.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    )
                };
                let backup_free = plan.backup.symlink_metadata().is_err();
                if ui
                    .add_enabled(
                        backup_free,
                        egui::Button::new(
                            self.tf("ui_archive_repack_backup", &[&file_name(&plan.backup)]),
                        ),
                    )
                    .clicked()
                {
                    chosen = Some(RepackChoice::BackupExisting);
                }
                if ui.button(self.t("ui_archive_repack_replace")).clicked() {
                    chosen = Some(RepackChoice::ReplaceExisting);
                }
                let suffixed_free = plan.suffixed_output.symlink_metadata().is_err();
                if ui
                    .add_enabled(
                        suffixed_free,
                        egui::Button::new(self.tf(
                            "ui_archive_repack_suffixed",
                            &[&file_name(&plan.suffixed_output)],
                        )),
                    )
                    .clicked()
                {
                    chosen = Some(RepackChoice::Suffixed);
                }
                ui.add_space(12.0);
                if ui.button(self.t("ui_cancel")).clicked() {
                    cancelled = true;
                }
            });
        if cancelled {
            self.archive.repack_choice_open = false;
        } else if let Some(choice) = chosen {
            self.archive.repack_choice_open = false;
            self.run_repack(Some(choice));
        }
    }

    fn run_repack(&mut self, choice: Option<RepackChoice>) {
        if self.busy.is_some() {
            return;
        }
        let input = PathBuf::from(&self.archive.input);
        if let Some(plan) = &self.archive.repack_plan {
            self.archive.done_output = Some(match choice {
                Some(RepackChoice::Suffixed) => plan.suffixed_output.clone(),
                _ => plan.output.clone(),
            });
        }
        let done_template = self.t("ui_archive_repack_done");
        let fail_text = format!(
            "{}\n{}",
            self.t("ui_archive_failed"),
            self.t("ui_archive_failed_reason")
        );
        self.spawn_job("ui_loading", move |tx| {
            // RAR extraction is native code: isolate it in a
            // child process, exactly like mod install.
            let rar = std::env::current_exe().map_or(
                modforge_core::archive::RarExtractor::InProcess,
                modforge_core::archive::RarExtractor::Subprocess,
            );
            let outcome = match modforge_core::archive::repack_archive(&input, choice, &rar) {
                Ok(report) => {
                    let mut text = done_template
                        .replace("{0}", &report.entries.to_string())
                        .replace("{1}", &modforge_core::util::human_bytes(report.input_bytes))
                        .replace(
                            "{2}",
                            &modforge_core::util::human_bytes(report.output_bytes),
                        );
                    use std::fmt::Write as _;
                    let _ = write!(
                        text,
                        "\n{}\n\u{2192} {}",
                        report.input.display(),
                        report.output.display()
                    );
                    if let Some(backup) = &report.backup {
                        let _ = write!(text, "\nbackup: {}", backup.display());
                    }
                    for warning in &report.warnings {
                        let _ = write!(text, "\nwarning: {warning}");
                    }
                    Ok(text)
                }
                Err(e) => Err(modforge_core::error::Error::msg(format!(
                    "{fail_text}\n{e}"
                ))),
            };
            let _ = tx.send(JobMsg::ArchiveDone(outcome));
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
                // The re-pack tab runs through run_repack.
                ArchiveMode::Repack => "Re-pack",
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
                ArchiveMode::Repack => Ok(()),
            };
            let outcome = match result {
                Ok(()) => Ok(format!(
                    "{success_text}\n{}\n\u{2192} {}",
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
