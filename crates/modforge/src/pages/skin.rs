//! skin page.

use super::{
    header, muted_label, muted_small, path_edit_row, primary_button, section_label, App, JobMsg,
    PathBuf, PathPick,
};
use modforge_core::error::Error;

impl App {
    pub(super) fn skin_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_skin"));
        muted_label(ui, "Patch .skin hiding groups (vertex-color alpha): checked groups are hidden when the item is equipped. Input can be a .skin file or a folder of them; output a file or folder.");
        match path_edit_row(
            ui,
            Some("Input:"),
            &mut self.skin.input,
            420.0,
            &[
                ("File…", PathPick::File("Skin", &["skin"])),
                ("Folder…", PathPick::Folder),
            ],
        ) {
            Some(0) => self.skin_inspect(),
            Some(_) => self.skin.current = None,
            None => {}
        }
        path_edit_row(
            ui,
            Some("Output:"),
            &mut self.skin.output,
            420.0,
            &[("Folder…", PathPick::Folder)],
        );
        if let Some(current) = &self.skin.current {
            muted_label(ui, current.as_str());
        }
        ui.add_space(8.0);
        section_label(ui, "Hiding groups");
        ui.horizontal(|ui| {
            for (i, group) in self.skin.groups.iter_mut().enumerate() {
                ui.checkbox(group, format!("{i}"));
            }
        });
        muted_small(
            ui,
            format!(
                "alpha byte: 0x{:02X}",
                modforge_core::skin::groups_to_alpha(self.skin.groups)
            ),
        );
        if primary_button(ui, "Patch").clicked() {
            self.skin_patch();
        }
    }

    pub(super) fn skin_inspect(&mut self) {
        let path = PathBuf::from(&self.skin.input);
        match std::fs::read(&path)
            .map_err(Error::from)
            .and_then(|data| modforge_core::skin::SkinFile::parse(&data))
        {
            Ok(skin) => match skin.hiding_groups() {
                Some(alpha) => {
                    self.skin.groups = modforge_core::skin::alpha_to_groups(alpha);
                    self.skin.current = Some(format!("Current alpha: 0x{alpha:02X}"));
                }
                None => {
                    self.skin.current =
                        Some("No vertex-color chunk — one will be generated".to_owned());
                }
            },
            Err(e) => self.skin.current = Some(format!("Cannot read: {e}")),
        }
    }

    pub(super) fn skin_patch(&mut self) {
        let input = PathBuf::from(self.skin.input.trim());
        let output = PathBuf::from(self.skin.output.trim());
        if self.skin.input.trim().is_empty() || self.skin.output.trim().is_empty() {
            self.warn("Pick input and output first".to_owned());
            return;
        }
        let alpha = modforge_core::skin::groups_to_alpha(self.skin.groups);
        // Folder mode reads/writes every .skin under the tree:
        // worker thread either way, result via SkinPatchDone.
        self.spawn_job("ui_loading", move |tx| {
            let patch_one = |src: &std::path::Path, dest: &std::path::Path| -> Result<(), Error> {
                let data = std::fs::read(src)?;
                let mut skin = modforge_core::skin::SkinFile::parse(&data)?;
                skin.patch_hiding_groups(alpha)?;
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(dest, skin.to_bytes())?;
                Ok(())
            };
            let result = if input.is_dir() {
                let mut files = Vec::new();
                modforge_core::pak::collect_files(&input, &mut files);
                files.retain(|f| {
                    f.extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("skin"))
                });
                if files.is_empty() {
                    Err(Error::msg("No .skin files in that folder"))
                } else {
                    let (mut ok, mut failed) = (0usize, Vec::new());
                    for file in &files {
                        let rel = file.strip_prefix(&input).unwrap_or(file);
                        match patch_one(file, &output.join(rel)) {
                            Ok(()) => ok += 1,
                            Err(e) => failed.push(format!("{}: {e}", file.display())),
                        }
                    }
                    if failed.is_empty() {
                        Ok(format!("Patched {ok} .skin file(s)"))
                    } else {
                        Err(Error::msg(format!(
                            "Patched {ok}, failed {}: {}",
                            failed.len(),
                            failed.join("; ")
                        )))
                    }
                }
            } else {
                let dest = if output.is_dir()
                    || !output
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("skin"))
                {
                    output.join(input.file_name().unwrap_or_default())
                } else {
                    output
                };
                patch_one(&input, &dest).map(|()| format!("Patched {}", dest.display()))
            };
            let _ = tx.send(JobMsg::SkinPatchDone(result));
        });
    }
}
