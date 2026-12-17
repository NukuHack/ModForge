//! audio page.

use super::{
    header, muted_label, muted_small, pick_file, pick_folder, search_field, truncate_ellipsis,
    vscroll_min, App, AudioState, JobMsg, PathBuf, ACCENT,
};

impl App {
    pub(super) fn audio_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_audio"));
        muted_label(ui, "Browse and play .ogg voiceover/audio files. Export packs Localization/Dialog into <Language>.pak.");
        ui.horizontal(|ui| {
            if ui.button("Open folder…").clicked()
                && let Some(dir) = pick_folder()
            {
                self.scan_audio_dir(dir);
            }
            if ui.button("Open file…").clicked()
                && let Some(file) = pick_file("Audio", &["ogg", "wav"])
            {
                self.play_audio(&file);
                self.audio.files = vec![file];
                self.audio.selected = Some(0);
                self.audio.filter_cache = None;
            }
            if self.audio.sink.as_ref().is_some_and(|s| !s.empty()) && ui.button("⏹ Stop").clicked()
            {
                if let Some(sink) = &self.audio.sink {
                    sink.stop();
                }
                self.audio.playing = None;
            }
            search_field(
                ui,
                &mut self.audio.search,
                "filter",
                220.0,
                Some("audio_search"),
            );
        });
        if let Some(dir) = &self.audio.dir {
            muted_small(
                ui,
                format!("{} ({} files)", dir.display(), self.audio.files.len()),
            );
        }
        ui.add_space(8.0);
        // Filtered indices cached by search text: cloning every
        // path and lowercasing each one per frame was the cost.
        if !self
            .audio
            .filter_cache
            .as_ref()
            .is_some_and(|(search, _)| *search == self.audio.search)
        {
            let needle = self.audio.search.clone();
            let indices: Vec<usize> = self
                .audio
                .files
                .iter()
                .enumerate()
                .filter(|(_, f)| {
                    needle.is_empty()
                        || modforge_core::util::contains_ignore_case(&f.to_string_lossy(), &needle)
                })
                .map(|(i, _)| i)
                .collect();
            self.audio.filter_cache = Some((needle, indices));
        }
        // Disjoint plain borrows: rows only read files/playing and
        // defer the play click, so no Rc is needed to span the closure.
        let list_height = self.page_list_height(170.0);
        let AudioState {
            files: audio_files,
            filter_cache,
            playing: audio_playing,
            selected: audio_selected,
            ..
        } = &self.audio;
        let files: &[usize] = filter_cache.as_ref().map_or(&[], |(_, indices)| indices);
        let mut play: Option<usize> = None;
        let mut select: Option<usize> = None;
        // Same two-column layout as Items/Materials: list ~42%,
        // detail fills the rest.
        ui.horizontal_top(|ui| {
            let list_width = (ui.available_width() * 0.42).max(280.0);
            let label_chars = (((list_width - 48.0) / 7.0) as usize).clamp(16, 80);
            ui.vertical(|ui| {
                ui.set_width(list_width);
                ui.set_max_width(list_width);
                if files.is_empty() {
                    muted_label(
                        ui,
                        "No audio loaded yet — open a folder/file, or Load now in Settings.",
                    );
                }
                vscroll_min("audio_list", 320.0, list_height).show_rows(
                    ui,
                    24.0,
                    files.len(),
                    |ui, range| {
                        for &idx in &files[range] {
                            let file = &audio_files[idx];
                            ui.horizontal(|ui| {
                                let playing = audio_playing.as_ref() == Some(file);
                                if ui.button(if playing { "⏸" } else { "▶" }).clicked() {
                                    play = Some(idx);
                                }
                                let name = file.file_name().map_or_else(
                                    || file.display().to_string(),
                                    |n| n.to_string_lossy().into_owned(),
                                );
                                if ui
                                    .selectable_label(
                                        *audio_selected == Some(idx),
                                        truncate_ellipsis(name, label_chars, label_chars),
                                    )
                                    .on_hover_text(file.display().to_string())
                                    .clicked()
                                {
                                    select = Some(idx);
                                }
                            });
                        }
                    },
                );
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                let Some(file) = audio_selected.and_then(|i| audio_files.get(i)) else {
                    muted_label(ui, "Select a file to inspect it.");
                    return;
                };
                ui.label(
                    egui::RichText::new(file.file_name().map_or_else(
                        || file.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    ))
                    .strong()
                    .color(ACCENT),
                );
                muted_small(ui, file.display().to_string());
                if let Ok(meta) = std::fs::metadata(file) {
                    muted_small(
                        ui,
                        format!(
                            "{} · {}",
                            modforge_core::util::human_bytes(meta.len()),
                            file.extension()
                                .map_or_else(String::new, |e| e.to_string_lossy().into_owned())
                        ),
                    );
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let playing = audio_playing.as_ref() == Some(file);
                    if ui
                        .button(if playing { "⏸ Playing" } else { "▶ Play" })
                        .clicked()
                    {
                        play = *audio_selected;
                    }
                    if ui.button("Copy path").clicked() {
                        ui.ctx().copy_text(file.display().to_string());
                    }
                });
            });
        });
        if let Some(idx) = select {
            self.audio.selected = Some(idx);
        }
        if let Some(idx) = play {
            self.audio.selected = Some(idx);
            let file = self.audio.files[idx].clone();
            self.play_audio(&file);
        }
    }

    pub(super) fn scan_audio_dir(&mut self, dir: PathBuf) {
        // Recursive walk of a user-picked folder can be large or
        // on a network drive: worker thread, JobMsg::AudioScanDone.
        self.spawn_job("ui_loading", move |tx| {
            let mut files = Vec::new();
            modforge_core::pak::collect_files(&dir, &mut files);
            files.retain(|f| {
                // Only what rodio is built to decode (lewton +
                // wav): listing mp3 here only produced errors.
                f.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("ogg") || e.eq_ignore_ascii_case("wav"))
            });
            files.sort();
            let _ = tx.send(JobMsg::AudioScanDone(dir, files));
        });
    }

    pub(super) fn play_audio(&mut self, file: &std::path::Path) {
        use rodio::Source as _;
        if self.audio.stream.is_none() {
            match rodio::OutputStream::try_default() {
                Ok((stream, handle)) => {
                    self.audio.sink = rodio::Sink::try_new(&handle).ok();
                    self.audio.stream = Some(stream);
                }
                Err(e) => {
                    self.error(format!("No audio output: {e}"));
                    return;
                }
            }
        }
        let Some(sink) = &self.audio.sink else {
            self.error("No audio output".to_owned());
            return;
        };
        sink.stop();
        match std::fs::File::open(file)
            .map(std::io::BufReader::new)
            .and_then(|r| rodio::Decoder::new(r).map_err(std::io::Error::other))
        {
            Ok(source) => {
                sink.append(source.convert_samples::<f32>());
                sink.play();
                self.audio.playing = Some(file.to_path_buf());
            }
            Err(e) => self.error(format!("Cannot play {}: {e}", file.display())),
        }
    }
}
