//! Audio page: browse/play `.ogg`/`.wav` from the game Data
//! paks, a mod folder, a folder, or a single pak/file, and
//! clone/extract preserving the inner path. Same layout and
//! loading rules as Files/ADB: picking a source loads
//! nothing, the Load button (or Settings) does. Pak entries
//! are indexed by name+size only; bytes read on play/clone.

use super::{
    header, load_button, mod_folder, muted_label, muted_small, pick_file, pick_folder,
    search_field, truncate_ellipsis, vscroll_min, App, AudioSource, JobMsg, PathBuf,
    PendingFileWrite, ACCENT, MUTED,
};
use modforge_core::audio::{collect_audio, read_audio, CollectedAudio};

impl App {
    pub(super) fn audio_page(&mut self, ui: &mut egui::Ui) {
        // Natural end: sink drains, clear playing so the row
        // button returns to the play triangle. Repaint while
        // playing so this is noticed without input.
        if self.audio.playing.is_some() {
            if self.audio.sink.as_ref().is_none_or(rodio::Sink::empty) {
                self.audio.playing = None;
                self.audio.duration = None;
                self.audio.scrub = None;
            } else if self.audio.sink.as_ref().is_some_and(|s| !s.is_paused()) {
                // Tight enough for a smooth progress bar.
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        header(ui, &self.t("ui_audio"));
        muted_label(ui, "Browse and play .ogg/.wav audio. Export packs Localization/Dialog into <Language>.pak.");
        ui.horizontal(|ui| {
            let mut source = self.audio.source.mod_index();
            self.mod_selector(ui, "audio_mod", &mut source, true);
            if source != self.audio.source.mod_index() {
                // Selector only picks the source; loading is the
                // Load button in the list area (or Settings).
                self.audio.source = AudioSource::from_mod_index(source);
            }
            if ui.button("Open folder…").clicked()
                && let Some(dir) = pick_folder()
            {
                let label = dir.display().to_string();
                self.load_audio_from(dir, label);
            }
            if ui.button("Open pak/file…").clicked()
                && let Some(file) = pick_file("Audio", &["pak", "ogg", "wav"])
            {
                let label = file.display().to_string();
                self.load_audio_from(file, label);
            }
            search_field(
                ui,
                &mut self.audio.search,
                "filter path",
                220.0,
                Some("audio_search"),
            );
            // Right of search, always allocated (disabled when
            // idle) so the search field never moves.
            let playing = self.audio.sink.as_ref().is_some_and(|s| !s.empty());
            if ui
                .add_enabled(playing, egui::Button::new("■ Stop"))
                .clicked()
            {
                self.stop_audio();
            }
        });
        if !self.audio.source_label.is_empty() {
            muted_small(
                ui,
                format!(
                    "{} — {} audio file(s)",
                    self.audio.source_label,
                    self.audio.entries.len()
                ),
            );
        }
        ui.add_space(8.0);

        // Filtered indices cached by search text.
        if self
            .audio
            .filter_cache
            .as_ref()
            .is_none_or(|(search, _)| *search != self.audio.search)
        {
            let needle = self.audio.search.clone();
            let indices: Vec<usize> = self
                .audio
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| e.matches_search(&needle))
                .map(|(i, _)| i)
                .collect();
            self.audio.filter_cache = Some((needle, indices));
        }

        let list_height = self.page_list_height(210.0);
        let mut select: Option<usize> = None;
        let mut play: Option<usize> = None;
        let mut load_clicked = false;
        // Same two-column layout as Files/ADB: fixed 42% list,
        // detail fills the rest.
        ui.horizontal_top(|ui| {
            let list_width = (ui.available_width() * 0.42).max(280.0);
            // Leave room for the play button + trailing
            // source/size label so rows never exceed the fixed
            // list width (scrollbar stays put).
            let label_chars = (((list_width - 190.0) / 7.0) as usize).clamp(16, 80);
            ui.vertical(|ui| {
                ui.set_width(list_width);
                ui.set_max_width(list_width);
                let entries = &self.audio.entries;
                let selected = self.audio.selected;
                let playing = &self.audio.playing;
                let indices: &[usize] = self
                    .audio
                    .filter_cache
                    .as_ref()
                    .map_or(&[], |(_, indices)| indices);
                if self.audio.loaded_source != Some(self.audio.source) {
                    if load_button(ui, "Load audio") {
                        load_clicked = true;
                    }
                    muted_label(
                        ui,
                        "Nothing loads by itself — Load, open a folder/pak, or Load now in Settings.",
                    );
                } else if indices.is_empty() {
                    muted_label(ui, "No audio files match.");
                }
                let row_count = if self.audio.loaded_source == Some(self.audio.source) {
                    indices.len()
                } else {
                    0
                };
                vscroll_min("audio_list", 300.0, list_height).show_rows(
                    ui,
                    24.0,
                    row_count,
                    |ui, range| {
                        for &idx in &indices[range] {
                            let entry = &entries[idx];
                            ui.horizontal(|ui| {
                                let is_playing =
                                    playing.as_deref() == Some(entry.location().as_str());
                                if ui.button(if is_playing { "♪" } else { "▶" }).clicked() {
                                    play = Some(idx);
                                }
                                if ui
                                    .selectable_label(
                                        selected == Some(idx),
                                        truncate_ellipsis(
                                            entry.inner.clone(),
                                            label_chars,
                                            label_chars,
                                        ),
                                    )
                                    .on_hover_text(entry.location())
                                    .clicked()
                                {
                                    select = Some(idx);
                                }
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} · {}",
                                        entry.source,
                                        modforge_core::util::human_bytes(entry.size)
                                    ))
                                    .color(MUTED)
                                    .size(11.0),
                                );
                            });
                        }
                    },
                );
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                if self.audio.loaded_source == Some(self.audio.source) {
                    self.audio_detail(ui);
                } else {
                    muted_label(ui, "Select an audio file to inspect it.");
                }
            });
        });
        if load_clicked {
            let source = self.audio.source;
            self.load_audio_source(source);
        }
        if let Some(idx) = select {
            self.audio.selected = Some(idx);
        }
        if let Some(idx) = play {
            self.audio.selected = Some(idx);
            if let Some(entry) = self.audio.entries.get(idx).cloned() {
                if self.audio.playing.as_deref() == Some(entry.location().as_str()) {
                    self.toggle_pause();
                } else {
                    self.play_audio(&entry);
                }
            }
        }
    }

    fn audio_detail(&mut self, ui: &mut egui::Ui) {
        let Some(selected) = self.audio.selected else {
            muted_label(ui, "Select an audio file to inspect it.");
            return;
        };
        let Some(entry) = self.audio.entries.get(selected).cloned() else {
            return;
        };
        ui.label(egui::RichText::new(entry.location()).strong().color(ACCENT));
        muted_small(
            ui,
            format!(
                "{} · {} · {}{}",
                entry.extension(),
                modforge_core::util::human_bytes(entry.size),
                entry.inner,
                if entry.loose.is_some() {
                    " · loose file"
                } else {
                    " · inside a pak"
                }
            ),
        );
        ui.add_space(8.0);
        self.audio_player_bar(ui, &entry);
        ui.add_space(8.0);
        let mut action: Option<AudioAction> = None;
        ui.horizontal(|ui| {
            if ui.button("Copy path").clicked() {
                ui.ctx().copy_text(entry.inner.clone());
                self.success("Inner path copied.".to_owned());
            }
            ui.separator();
            let mut clone_mod = self.audio.clone_mod;
            self.mod_selector(ui, "audio_clone_mod", &mut clone_mod, false);
            self.audio.clone_mod = clone_mod;
            if ui
                .add_enabled(clone_mod.is_some(), egui::Button::new("Clone into mod"))
                .on_hover_text("Copy to <mod>/Data/<inner path>")
                .clicked()
            {
                action = Some(AudioAction::Clone);
            }
            if ui.button("Extract to…").clicked() {
                action = Some(AudioAction::Extract);
            }
        });
        match action {
            Some(AudioAction::Clone) => self.clone_selected_audio(),
            Some(AudioAction::Extract) => self.extract_selected_audio(),
            None => {}
        }
    }

    /// Player bar for the selected file: play/pause, restart,
    /// stop, elapsed/total, and a click/drag progress bar.
    /// Seeking a file that is not playing starts it at the
    /// chosen position; unknown length disables the bar.
    fn audio_player_bar(&mut self, ui: &mut egui::Ui, entry: &CollectedAudio) {
        let is_current = self.audio.playing.as_deref() == Some(entry.location().as_str());
        let paused = self.audio.sink.as_ref().is_some_and(rodio::Sink::is_paused);
        let duration = if is_current {
            self.audio.duration
        } else {
            self.probe_duration(entry)
        };
        let elapsed = if is_current {
            self.audio
                .sink
                .as_ref()
                .map_or(std::time::Duration::ZERO, rodio::Sink::get_pos)
        } else {
            std::time::Duration::ZERO
        };
        let shown = match (self.audio.scrub, duration) {
            (Some(frac), Some(total)) => total.mul_f32(frac.clamp(0.0, 1.0)),
            _ => elapsed.min(duration.unwrap_or(elapsed)),
        };
        ui.horizontal(|ui| {
            let label = if is_current && !paused {
                "♪ Pause"
            } else if is_current {
                "▶ Resume"
            } else {
                "▶ Play"
            };
            if ui.button(label).clicked() {
                if is_current {
                    self.toggle_pause();
                } else {
                    self.play_audio(entry);
                }
            }
            if ui
                .add_enabled(duration.is_some(), egui::Button::new("Restart"))
                .clicked()
            {
                self.seek_audio(entry, std::time::Duration::ZERO);
            }
            if ui
                .add_enabled(is_current, egui::Button::new("■ Stop"))
                .clicked()
            {
                self.stop_audio();
            }
            ui.label(format!(
                "{} / {}",
                format_time(shown),
                duration.map_or_else(|| "--:--".to_owned(), format_time)
            ));
            if is_current && paused {
                muted_small(ui, "paused");
            }
        });
        // Progress bar: click or drag to an exact position.
        let width = ui.available_width();
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, 18.0), egui::Sense::click_and_drag());
        let frac = match (self.audio.scrub, duration) {
            (Some(frac), _) => frac.clamp(0.0, 1.0),
            (None, Some(total)) if !total.is_zero() => {
                (shown.as_secs_f32() / total.as_secs_f32()).clamp(0.0, 1.0)
            }
            _ => 0.0,
        };
        let painter = ui.painter();
        let track = egui::Rect::from_min_max(
            egui::pos2(rect.left(), rect.center().y - 3.0),
            egui::pos2(rect.right(), rect.center().y + 3.0),
        );
        painter.rect_filled(track, 3.0, MUTED);
        if frac > 0.0 {
            let filled = egui::Rect::from_min_max(
                track.min,
                egui::pos2(track.left() + track.width() * frac, track.bottom()),
            );
            painter.rect_filled(filled, 3.0, ACCENT);
        }
        if duration.is_some() {
            painter.circle_filled(
                egui::pos2(track.left() + track.width() * frac, rect.center().y),
                7.0,
                ACCENT,
            );
        }
        if let Some(total) = duration {
            let pointer_frac = response
                .interact_pointer_pos()
                .map(|pos| ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0));
            if response.dragged() {
                self.audio.scrub = pointer_frac;
            }
            if (response.clicked() || response.drag_stopped())
                && let Some(frac) = pointer_frac.or(self.audio.scrub)
            {
                self.audio.scrub = None;
                self.seek_audio(entry, seek_target(total, frac));
            }
        } else {
            muted_small(ui, "Length unknown — seeking unavailable for this file.");
        }
    }

    fn stop_audio(&mut self) {
        if let Some(sink) = &self.audio.sink {
            sink.stop();
        }
        self.audio.playing = None;
        self.audio.duration = None;
        self.audio.scrub = None;
    }

    fn toggle_pause(&self) {
        if let Some(sink) = &self.audio.sink {
            if sink.is_paused() {
                sink.play();
            } else {
                sink.pause();
            }
        }
    }

    /// Seek the selected file to `target`, starting playback
    /// first if it is not the current track. Seeking to/past
    /// the end stops instead.
    fn seek_audio(&mut self, entry: &CollectedAudio, target: std::time::Duration) {
        let is_current = self.audio.playing.as_deref() == Some(entry.location().as_str());
        if !is_current {
            self.play_audio(entry);
            if self.audio.playing.as_deref() != Some(entry.location().as_str()) {
                return; // playback failed, error already shown
            }
        }
        if let Some(total) = self.audio.duration
            && target >= total
        {
            self.stop_audio();
            return;
        }
        if let Some(sink) = &self.audio.sink
            && let Err(e) = sink.try_seek(target)
        {
            self.warn(format!("Cannot seek in {}: {e}", entry.location()));
        }
    }

    /// Length of a file that is not playing, probed by
    /// decoding its header once and cached by location.
    fn probe_duration(&mut self, entry: &CollectedAudio) -> Option<std::time::Duration> {
        if let Some((location, duration)) = &self.audio.probe
            && *location == entry.location()
        {
            return *duration;
        }
        let duration = probe_duration_of(entry);
        self.audio.probe = Some((entry.location(), duration));
        duration
    }

    /// Load audio for the selector source: base game Data, or
    /// the selected mod's folder (loose + its paks).
    pub fn load_audio_source(&mut self, source: AudioSource) {
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let game_dir = forge.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            self.warn("No game directory configured (Settings).".to_owned());
            return;
        }
        match source {
            AudioSource::BaseGame => {
                let data = PathBuf::from(&game_dir).join("Data");
                self.load_audio_from(data, format!("{game_dir}/Data"));
            }
            AudioSource::Mod(index) => {
                let Some(m) = forge.mods.get(index) else {
                    return;
                };
                let folder = mod_folder(&game_dir, &m.id);
                let label = format!("mod {}", m.id);
                self.load_audio_from(folder, label);
            }
        }
    }

    pub fn load_audio_from(&mut self, path: PathBuf, label: String) {
        self.audio.loaded_source = Some(self.audio.source);
        self.spawn_job("ui_loading", move |tx| {
            let (entries, skipped) = collect_audio(&path);
            let _ = tx.send(JobMsg::AudioLoaded(label, entries, skipped));
        });
    }

    fn clone_selected_audio(&mut self) {
        let Some(mod_index) = self.audio.clone_mod else {
            return;
        };
        let Some(entry) = self
            .audio
            .selected
            .and_then(|i| self.audio.entries.get(i).cloned())
        else {
            return;
        };
        // Loose files collected from a mod folder carry a
        // Data/ prefix; pak entries and game-Data loose files
        // do not. Clone target is always <mod>/Data/<inner>.
        let inner = entry
            .inner
            .strip_prefix("Data/")
            .unwrap_or(&entry.inner)
            .to_owned();
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let Some(m) = forge.mods.get(mod_index) else {
            return;
        };
        let base = mod_folder(&forge.user_config.game_dir, &m.id).join("Data");
        let done = format!("Cloned {inner} into mod {}", m.id);
        self.write_audio_preserving(base, inner, &entry, done);
    }

    fn extract_selected_audio(&mut self) {
        let Some(entry) = self
            .audio
            .selected
            .and_then(|i| self.audio.entries.get(i).cloned())
        else {
            return;
        };
        let Some(dir) = pick_folder() else {
            return;
        };
        let inner = entry
            .inner
            .strip_prefix("Data/")
            .unwrap_or(&entry.inner)
            .to_owned();
        let done = format!("Extracted {inner} to {}", dir.display());
        self.write_audio_preserving(dir, inner, &entry, done);
    }

    fn write_audio_preserving(
        &mut self,
        base: PathBuf,
        inner: String,
        entry: &CollectedAudio,
        done_message: String,
    ) {
        let bytes = match read_audio(entry) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.error(e.to_string());
                return;
            }
        };
        match modforge_core::files::write_preserving(&base, &inner, &bytes, false) {
            Ok(true) => self.success(done_message),
            Ok(false) => {
                let target = base.join(&inner);
                self.audio.pending_write = Some(PendingFileWrite {
                    base,
                    inner,
                    bytes,
                    done_message,
                });
                self.confirm(
                    "Overwrite existing file?".to_owned(),
                    format!("{} already exists. Overwrite it?", target.display()),
                    crate::app::ConfirmAction::OverwriteFile,
                );
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    pub fn run_pending_audio_write(&mut self) {
        let Some(pending) = self.audio.pending_write.take() else {
            return;
        };
        match modforge_core::files::write_preserving(
            &pending.base,
            &pending.inner,
            &pending.bytes,
            true,
        ) {
            Ok(_) => self.success(pending.done_message),
            Err(e) => self.error(e.to_string()),
        }
    }

    pub(super) fn play_audio(&mut self, entry: &CollectedAudio) {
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
        // Loose files stream from disk; pak entries read into
        // memory (one voice line, not the whole pak).
        let result = match &entry.loose {
            Some(path) => std::fs::File::open(path)
                .map_err(|e| e.to_string())
                .and_then(|f| decode_into(sink, std::io::BufReader::new(f))),
            None => read_audio(entry)
                .map_err(|e| e.to_string())
                .and_then(|bytes| decode_into(sink, std::io::Cursor::new(bytes))),
        };
        match result {
            Ok(duration) => {
                sink.play();
                self.audio.playing = Some(entry.location());
                self.audio.duration = duration;
                self.audio.probe = Some((entry.location(), duration));
                self.audio.scrub = None;
            }
            Err(e) => self.error(format!("Cannot play {}: {e}", entry.location())),
        }
    }
}

fn decode_into<R: std::io::Read + std::io::Seek + Send + Sync + 'static>(
    sink: &rodio::Sink,
    reader: R,
) -> Result<Option<std::time::Duration>, String> {
    use rodio::Source as _;
    let source = rodio::Decoder::new(reader).map_err(|e| e.to_string())?;
    let duration = source.total_duration();
    sink.append(source.convert_samples::<f32>());
    Ok(duration)
}

enum AudioAction {
    Clone,
    Extract,
}

/// `m:ss`, or `h:mm:ss` past an hour.
fn format_time(duration: std::time::Duration) -> String {
    let secs = duration.as_secs();
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Bar fraction to seek target, clamped into the track.
fn seek_target(total: std::time::Duration, frac: f32) -> std::time::Duration {
    total.mul_f32(frac.clamp(0.0, 1.0))
}

fn probe_duration_of(entry: &CollectedAudio) -> Option<std::time::Duration> {
    use rodio::Source as _;
    if let Some(path) = &entry.loose {
        let file = std::fs::File::open(path).ok()?;
        rodio::Decoder::new(std::io::BufReader::new(file))
            .ok()?
            .total_duration()
    } else {
        let bytes = read_audio(entry).ok()?;
        rodio::Decoder::new(std::io::Cursor::new(bytes))
            .ok()?
            .total_duration()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn vorbis_ogg_decodes() {
        // Regression: rodio's feature is `vorbis` (enabling the
        // lewton dependency alone compiles no decoder, so every
        // .ogg failed with "Unrecognized format").
        use rodio::Source as _;
        let bytes = include_bytes!("../../tests/fixtures/tone.ogg");
        let decoder = rodio::Decoder::new(std::io::Cursor::new(bytes.to_vec()))
            .expect("ogg vorbis fixture decodes");
        assert_eq!(decoder.channels(), 1);
        assert!(decoder.count() > 0, "fixture yields samples");
    }

    #[test]
    fn time_format_and_seek_clamp() {
        use super::{format_time, seek_target};
        use std::time::Duration;
        assert_eq!(format_time(Duration::ZERO), "0:00");
        assert_eq!(format_time(Duration::from_secs(65)), "1:05");
        assert_eq!(format_time(Duration::from_secs(3661)), "1:01:01");
        let total = Duration::from_secs(100);
        assert_eq!(seek_target(total, 0.5), Duration::from_secs(50));
        assert_eq!(seek_target(total, -1.0), Duration::ZERO);
        assert_eq!(seek_target(total, 2.0), total);
    }
}
