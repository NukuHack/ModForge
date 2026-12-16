//! audio page.

use super::{
    header, muted_label, muted_small, pick_file, pick_folder, search_field, vscroll_min, App,
    AudioState, JobMsg, PathBuf, MUTED,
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
            ..
        } = &self.audio;
        let files: &[usize] = filter_cache.as_ref().map_or(&[], |(_, indices)| indices);
        let mut play: Option<usize> = None;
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
                        ui.label(file.file_name().map_or_else(
                            || std::borrow::Cow::Owned(file.display().to_string()),
                            |n| n.to_string_lossy(),
                        ));
                        ui.label(
                            egui::RichText::new(file.to_string_lossy().as_ref())
                                .color(MUTED)
                                .size(11.0),
                        );
                    });
                }
            },
        );
        if let Some(idx) = play {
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
