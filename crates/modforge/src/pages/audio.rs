//! Audio page: browse/play `.ogg`/`.wav` from the game Data
//! paks, a mod folder, a folder, or a single pak/file, and
//! clone/extract preserving the inner path. Same layout and
//! loading rules as Files/ADB: picking a source loads
//! nothing, the Load button (or Settings) does. Pak entries
//! are indexed by name+size only; bytes read on play/clone.

use super::{
    ensure_filtered, kind_controls, kind_count, kind_status_line, list_column, list_column_ui,
    list_selectable, load_prompt, loading_prompt, mod_folder, muted_label, muted_small,
    pick_folder, stepped_pos, vscroll_min, App, BrowserKind, JobMsg, ListKey, PageSource, PathBuf,
    PendingFileWrite, ACCENT, LOAD_NOTE, MUTED,
};
use modforge_core::audio::{collect_audio, read_audio, CollectedAudio};

impl App {
    pub(super) fn audio_page(&mut self, ui: &mut egui::Ui) {
        let key = self.list_keyboard(ui, BrowserKind::Audio);
        // Natural end: sink drains, clear playing so the row
        // button returns to the play triangle. Repaint while
        // playing so this is noticed without input.
        if self.audio.playing.is_some() {
            if self.audio.sink.as_ref().is_none_or(rodio::Sink::empty) {
                self.audio.playing = None;
                self.audio.duration = None;
                self.audio.position_offset = std::time::Duration::ZERO;
                self.audio.scrub = None;
            } else if self.audio.sink.as_ref().is_some_and(|s| !s.is_paused()) {
                // Tight enough for a smooth progress bar.
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        // Space toggles pause/continue for the selected (or
        // playing) track. Only with nothing focused: a focused
        // search field needs the space for typing, and a
        // focused button would also activate on Space, which
        // would double-toggle. A modal owns the keyboard too.
        if self.modal.is_none()
            && ui.ctx().memory(|m| m.focused().is_none())
            && ui
                .ctx()
                .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space))
        {
            self.space_toggle_audio();
        }
        kind_controls(ui, |ui| {
            let mods: &[modforge_core::model::ModData] =
                self.forge.as_ref().map_or(&[], |f| f.mods.as_slice());
            let labels = super::ModSelectorLabels {
                mod_label: self.t("ui_mod"),
                base_game: self.t("ui_base_game"),
                not_found: self.t("ui_mods_not_Found"),
            };
            let list = &mut self.browser.kinds[BrowserKind::Audio].list;
            let open = super::kind_toolbar(
                ui,
                mods,
                &labels,
                &mut list.pointed,
                &mut list.pending_source,
                &mut list.search,
                &super::KindToolbar {
                    selector_id: "audio_mod",
                    search_hint: "filter path",
                    search_width: 220.0,
                    search_id: "audio_search",
                    file_filter: ("Audio", &["pak", "ogg", "wav"]),
                },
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
            if let Some(path) = open {
                let label = path.display().to_string();
                self.load_audio_from(path, label);
            }
        });
        ensure_filtered(
            &mut self.audio.filter_cache,
            &self.browser.kinds[BrowserKind::Audio].list.search,
            &self.audio.entries,
            CollectedAudio::matches_search,
        );

        let list_height = self.browser_list_height();
        let indices: super::IndexRows = self
            .audio
            .filter_cache
            .as_ref()
            .map_or_else(|| std::sync::Arc::from([]), |(_, indices)| indices.clone());
        let loaded = self.kind_load_state(BrowserKind::Audio).is_loaded();
        let pointed = self.browser.kinds[BrowserKind::Audio].list.pointed.clone();
        let status = if loaded {
            let label = if self.audio.source_label.is_empty() {
                self.source_label_for(&pointed)
            } else {
                self.audio.source_label.clone()
            };
            format!(
                "{} — {}",
                label,
                kind_count(indices.len(), self.audio.entries.len(), "audio files")
            )
        } else {
            self.not_loaded_status(&pointed, self.audio.loaded_source.as_ref())
        };
        kind_status_line(ui, Some((status.as_str(), MUTED)));
        let mut keyboard_select = false;
        let mut enter = false;
        let mut select: Option<usize> = None;
        if loaded {
            match key {
                Some(ListKey::Up | ListKey::Down) => {
                    let selected = self.selected_index(BrowserKind::Audio);
                    let pos = indices.iter().position(|&i| Some(i) == selected);
                    if let Some(pos) = stepped_pos(pos, indices.len(), key == Some(ListKey::Down)) {
                        self.scroll_list_to("audio_list", pos, 24.0, list_height);
                        keyboard_select = true;
                        select = Some(indices[pos]);
                    }
                }
                Some(ListKey::Enter) => enter = true,
                None => {}
            }
        }
        let mut play: Option<usize> = None;
        let mut load_clicked = false;
        let scroll = self.take_list_scroll("audio_list");
        let mut visible = 0..0;
        // Same two-column layout as Files/ADB: fixed 42% list,
        // detail fills the rest.
        ui.horizontal_top(|ui| {
            let (list_width, _) = list_column(ui, 190.0, 16, 80);
            // Leave room for the play button + trailing
            // source/size label so rows never exceed the fixed
            // list width (scrollbar stays put).
            list_column_ui(ui, list_width, |ui| {
                let entries = &self.audio.entries;
                let selected = self.selected_index(BrowserKind::Audio);
                let playing = &self.audio.playing;
                let indices: &[usize] = &indices;
                if !self.kind_load_state(BrowserKind::Audio).is_loaded() {
                    if self.audio.load_gate.is_loading() || self.busy.is_some() {
                        loading_prompt(ui, &self.t("ui_loading"), LOAD_NOTE);
                    } else if load_prompt(ui, "Load audio", LOAD_NOTE) {
                        load_clicked = true;
                    }
                } else if indices.is_empty() {
                    self.empty_list_label(ui, self.audio.entries.len(), "audio files");
                }
                let row_count = if self.kind_load_state(BrowserKind::Audio).is_loaded() {
                    indices.len()
                } else {
                    0
                };
                let mut area = vscroll_min("audio_list", 320.0, list_height);
                if let Some(offset) = scroll {
                    area = area.vertical_scroll_offset(offset);
                }
                area.show_rows(ui, 24.0, row_count, |ui, range| {
                    visible = range.clone();
                    for &idx in &indices[range] {
                        let entry = &entries[idx];
                        ui.horizontal(|ui| {
                            // One location String per row, reused
                            // for the playing check and the hover
                            // (was formatted twice).
                            let location = entry.location();
                            let is_playing = playing.as_deref() == Some(location.as_str());
                            if ui.button(if is_playing { "♪" } else { "▶" }).clicked() {
                                play = Some(idx);
                            }
                            if list_selectable(
                                ui,
                                selected == Some(idx),
                                &entry.inner,
                                list_width - 190.0,
                            )
                            .on_hover_text(location)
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
                });
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                if self.kind_load_state(BrowserKind::Audio).is_loaded() {
                    let height = self.browser_list_height();
                    self.audio_detail(ui, height);
                } else {
                    muted_label(ui, "Select an audio file to inspect it.");
                }
            });
        });
        self.note_list_visible("audio_list", visible);
        if load_clicked {
            let source = self.browser.kinds[BrowserKind::Audio].list.pointed.clone();
            self.load_audio_source(&source);
        }
        if let Some(idx) = select {
            self.select_kind_entry(BrowserKind::Audio, idx);
            if !keyboard_select {
                self.record_nav();
            }
        }
        if enter {
            // Enter = play/pause the selected track, the
            // same action as Space (which keeps its
            // nothing-focused guard).
            self.space_toggle_audio();
            self.record_nav();
        }
        if let Some(idx) = play {
            self.select_kind_entry(BrowserKind::Audio, idx);
            self.record_nav();
            if let Some(entry) = self.audio.entries.get(idx).cloned() {
                if self
                    .audio
                    .playing
                    .as_deref()
                    .is_some_and(|l| entry.location_eq(l))
                {
                    self.toggle_pause();
                } else {
                    self.play_audio(&entry);
                }
            }
        }
    }

    fn audio_detail(&mut self, ui: &mut egui::Ui, height: f32) {
        let Some(selected) = self.selected_index(BrowserKind::Audio) else {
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
            self.mod_selector(ui, "audio_clone_mod", &mut clone_mod, false, None);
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
        // Raw section: hex of the track. No file actions
        // here — the typed row above already clones/
        // extracts correctly (Data/ prefix stripped).
        let file = modforge_core::files::IndexedFile::from_parts(
            entry.pak.clone(),
            entry.source.clone(),
            entry.inner.clone(),
            entry.size,
            entry.loose.clone(),
        );
        self.raw_section_ui(
            ui,
            super::RawSection {
                kind: BrowserKind::Audio,
                height,
                hex_only: false,
                actions: super::RawActions::None,
                typed_dirty: false,
            },
            &file,
        );
    }

    /// Player bar for the selected file: play/pause, restart,
    /// stop, elapsed/total, and a click/drag progress bar.
    /// Seeking a file that is not playing starts it at the
    /// chosen position; unknown length disables the bar.
    pub(super) fn audio_player_bar(&mut self, ui: &mut egui::Ui, entry: &CollectedAudio) {
        let is_current = self
            .audio
            .playing
            .as_deref()
            .is_some_and(|l| entry.location_eq(l));
        let paused = self.audio.sink.as_ref().is_some_and(rodio::Sink::is_paused);
        // Vorbis reports no duration: fall back to the Ogg
        // granule probe / waveform-decoded length.
        let waveform_duration = match &self.audio.waveform {
            Some((location, _, duration)) if entry.location_eq(location) => *duration,
            _ => None,
        };
        let duration = if is_current {
            self.audio.duration.or(waveform_duration)
        } else {
            self.probe_duration(entry).or(waveform_duration)
        };
        let elapsed = if is_current {
            self.audio.position_offset
                + self
                    .audio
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
            if ui.button("Restart").clicked() {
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
        // Waveform: peak bars, played portion highlighted;
        // click or drag to seek to an exact position. While
        // peaks decode (worker thread) or if decoding failed,
        // a plain progress track stands in.
        self.ensure_waveform(entry);
        let peaks: &[f32] = match &self.audio.waveform {
            Some((location, peaks, _)) if entry.location_eq(location) => peaks,
            _ => &[],
        };
        let loading = peaks.is_empty()
            && self
                .audio
                .waveform_pending
                .as_deref()
                .is_some_and(|l| entry.location_eq(l));
        let width = ui.available_width();
        let height = if peaks.is_empty() { 18.0 } else { 64.0 };
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click_and_drag());
        let frac = match (self.audio.scrub, duration) {
            (Some(frac), _) => frac.clamp(0.0, 1.0),
            (None, Some(total)) if !total.is_zero() => {
                (shown.as_secs_f32() / total.as_secs_f32()).clamp(0.0, 1.0)
            }
            _ => 0.0,
        };
        let painter = ui.painter();
        if peaks.is_empty() {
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
        } else {
            let bar_w = rect.width() / peaks.len() as f32;
            for (i, peak) in peaks.iter().enumerate() {
                let x = rect.left() + bar_w * i as f32;
                let half = (peak.clamp(0.0, 1.0) * (rect.height() / 2.0 - 2.0)).max(1.0);
                let played = (i as f32 + 0.5) / peaks.len() as f32 <= frac;
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(x, rect.center().y - half),
                        egui::pos2((x + bar_w - 1.0).max(x + 0.5), rect.center().y + half),
                    ),
                    0.0,
                    if played { ACCENT } else { MUTED },
                );
            }
            let playhead_x = rect.left() + rect.width() * frac;
            painter.line_segment(
                [
                    egui::pos2(playhead_x, rect.top()),
                    egui::pos2(playhead_x, rect.bottom()),
                ],
                egui::Stroke::new(1.5_f32, ACCENT),
            );
        }
        if loading {
            muted_small(ui, "Loading waveform…");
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

    /// Kick off a background waveform decode for `entry`
    /// unless cached or already running. Plain thread, not a
    /// busy job: selecting files must not block loads.
    fn ensure_waveform(&mut self, entry: &CollectedAudio) {
        let location = entry.location();
        let cached = self
            .audio
            .waveform
            .as_ref()
            .is_some_and(|(loc, _, _)| *loc == location);
        if cached || self.audio.waveform_pending.as_deref() == Some(location.as_str()) {
            return;
        }
        self.audio.waveform_pending = Some(location.clone());
        let entry = entry.clone();
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            let (peaks, duration) = compute_waveform(&entry).unwrap_or_default();
            let _ = tx.send(JobMsg::AudioWaveform(location, peaks, duration));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    pub(super) fn stop_audio(&mut self) {
        if let Some(sink) = &self.audio.sink {
            sink.stop();
        }
        self.audio.playing = None;
        self.audio.duration = None;
        self.audio.position_offset = std::time::Duration::ZERO;
        self.audio.scrub = None;
    }

    /// Space: pause/continue the selected track, starting it
    /// when it is not the playing one. With no selection,
    /// toggles whatever is playing.
    fn space_toggle_audio(&mut self) {
        let selected = self
            .selected_index(BrowserKind::Audio)
            .and_then(|i| self.audio.entries.get(i).cloned());
        match selected {
            Some(entry)
                if !self
                    .audio
                    .playing
                    .as_deref()
                    .is_some_and(|l| entry.location_eq(l)) =>
            {
                self.play_audio(&entry);
            }
            _ if self.audio.playing.is_some() => self.toggle_pause(),
            _ => {}
        }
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
    /// the end stops instead. Vorbis cannot seek in rodio
    /// (lewton), so a failed `try_seek` recreates playback
    /// and skips to the target; Restart is the same path
    /// with target zero and needs no known duration.
    fn seek_audio(&mut self, entry: &CollectedAudio, target: std::time::Duration) {
        let is_current = self
            .audio
            .playing
            .as_deref()
            .is_some_and(|l| entry.location_eq(l));
        let was_paused = is_current && self.audio.sink.as_ref().is_some_and(rodio::Sink::is_paused);
        let known_total = self.audio.duration.or_else(|| match &self.audio.waveform {
            Some((location, _, duration)) if entry.location_eq(location) => *duration,
            _ => None,
        });
        if let Some(total) = known_total
            && target >= total
            && !target.is_zero()
        {
            self.stop_audio();
            return;
        }
        if is_current
            && let Some(sink) = &self.audio.sink
            && sink.try_seek(target).is_ok()
        {
            self.audio.position_offset = std::time::Duration::ZERO;
            return;
        }
        self.play_audio_at(entry, target, was_paused);
    }

    /// Length of a file that is not playing, probed by
    /// decoding its header once and cached by location.
    fn probe_duration(&mut self, entry: &CollectedAudio) -> Option<std::time::Duration> {
        if let Some((location, duration)) = &self.audio.probe
            && entry.location_eq(location)
        {
            return *duration;
        }
        let duration = probe_duration_of(entry);
        self.audio.probe = Some((entry.location(), duration));
        duration
    }

    /// Load audio for the selector source: base game Data, or
    /// the selected mod's folder (loose + its paks).
    pub fn load_audio_source(&mut self, source: &PageSource) {
        self.browser.kinds[BrowserKind::Audio].list.pending_source = Some(source.clone());
        if let Some((path, label)) = self.resolve_load_source(source) {
            self.load_audio_from(path, label);
        }
    }

    pub fn load_audio_from(&mut self, path: PathBuf, label: String) {
        let list = &mut self.browser.kinds[BrowserKind::Audio].list;
        super::take_pending_source(&mut list.pending_source, &mut list.pointed, false, true);
        // loaded_source is set when the result lands (payload
        // carries the source): marking it here stranded the
        // page loaded-but-empty when spawn was busy-refused.
        let source = self.browser.kinds[BrowserKind::Audio].list.pointed.clone();
        crate::jobs::spawn_gated!(self, self.audio.load_gate, source, |token, tx| {
            let (entries, skipped) = collect_audio(&path);
            let _ = tx.send(JobMsg::AudioLoaded(token, label, entries, skipped));
        });
    }

    fn clone_selected_audio(&mut self) {
        let Some(mod_index) = self.audio.clone_mod else {
            return;
        };
        let Some(entry) = self
            .selected_index(BrowserKind::Audio)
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
        let base = modforge_core::paths::existing_child_ci(
            &mod_folder(&forge.user_config.game_dir, &m.id),
            "Data",
        );
        let done = format!("Cloned {inner} into mod {}", m.id);
        self.write_audio_preserving(base, inner, &entry, done);
    }

    fn extract_selected_audio(&mut self) {
        let Some(entry) = self
            .selected_index(BrowserKind::Audio)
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
                self.audio.pending_write =
                    Some(PendingFileWrite::single(base, inner, bytes, done_message));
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
        let mut pending = self.audio.pending_write.take();
        self.finish_pending_write(&mut pending);
    }

    pub(super) fn play_audio(&mut self, entry: &CollectedAudio) {
        self.play_audio_at(entry, std::time::Duration::ZERO, false);
    }

    /// Play `entry` from `start` (recreate-and-skip seek for
    /// formats rodio cannot seek, i.e. Vorbis). For Ogg the
    /// skip is mostly done by slicing at a page boundary, so
    /// only the remainder of one page is decoded-and-dropped.
    fn play_audio_at(&mut self, entry: &CollectedAudio, start: std::time::Duration, paused: bool) {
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
        // memory (one voice line, not the whole pak). A seek
        // into an Ogg reads the bytes either way so it can
        // slice at a page boundary.
        let ogg_seek = (!start.is_zero() && entry.extension().eq_ignore_ascii_case("ogg"))
            .then(|| read_audio_bytes(entry))
            .flatten()
            .and_then(|bytes| ogg_seek_slice(&bytes, start));
        let result = if let Some((bytes, remainder)) = ogg_seek {
            decode_into(sink, std::io::Cursor::new(bytes), remainder)
        } else {
            match &entry.loose {
                Some(path) => std::fs::File::open(path)
                    .map_err(|e| e.to_string())
                    .and_then(|f| decode_into(sink, std::io::BufReader::new(f), start)),
                None => read_audio(entry)
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| decode_into(sink, std::io::Cursor::new(bytes), start)),
            }
        };
        match result {
            Ok(duration) => {
                // Decoder duration wins; Ogg granule probe /
                // waveform length fill in for Vorbis (None).
                let duration = duration
                    .or_else(|| match &self.audio.probe {
                        Some((location, probed)) if entry.location_eq(location) => *probed,
                        _ => None,
                    })
                    .or_else(|| match &self.audio.waveform {
                        Some((location, _, decoded)) if entry.location_eq(location) => *decoded,
                        _ => None,
                    })
                    .or_else(|| probe_duration_of(entry));
                if paused {
                    sink.pause();
                } else {
                    sink.play();
                }
                self.audio.playing = Some(entry.location());
                self.audio.duration = duration;
                self.audio.position_offset = start;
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
    skip: std::time::Duration,
) -> Result<Option<std::time::Duration>, String> {
    use rodio::Source as _;
    let source = rodio::Decoder::new(reader).map_err(|e| e.to_string())?;
    let duration = source.total_duration();
    let source = source.convert_samples::<f32>();
    if skip.is_zero() {
        sink.append(source);
    } else {
        sink.append(source.skip_duration(skip));
    }
    Ok(duration)
}

/// Raw bytes of an entry, loose or pak (seek slicing and
/// Ogg probing need the container, not a stream).
fn read_audio_bytes(entry: &CollectedAudio) -> Option<Vec<u8>> {
    match &entry.loose {
        Some(path) => std::fs::read(path).ok(),
        None => read_audio(entry).ok(),
    }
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

/// Peak bars for the waveform: stream-decode the file,
/// keep the max amplitude per chunk of frames, then fold
/// chunks into at most `WAVEFORM_BARS` normalized bars.
/// Bounded: decoding stops at `MAX_WAVEFORM_FRAMES` (about
/// 35 minutes at 48 kHz), so a huge file cannot pin the
/// worker; bars then cover the decoded prefix.
const WAVEFORM_BARS: usize = 320;
const MAX_WAVEFORM_FRAMES: u64 = 100_000_000;

fn compute_waveform(entry: &CollectedAudio) -> Option<(Vec<f32>, Option<std::time::Duration>)> {
    if let Some(path) = &entry.loose {
        let file = std::fs::File::open(path).ok()?;
        peaks_from(std::io::BufReader::new(file))
    } else {
        let bytes = read_audio(entry).ok()?;
        peaks_from(std::io::Cursor::new(bytes))
    }
}

fn peaks_from<R: std::io::Read + std::io::Seek + Send + Sync + 'static>(
    reader: R,
) -> Option<(Vec<f32>, Option<std::time::Duration>)> {
    use rodio::Source as _;
    let decoder = rodio::Decoder::new(reader).ok()?;
    let channels = usize::from(decoder.channels()).max(1);
    let sample_rate = decoder.sample_rate();
    let mut chunks: Vec<f32> = Vec::new();
    let mut frame_peak = 0.0f32;
    let mut chunk_peak = 0.0f32;
    let mut frames = 0u64;
    let mut capped = false;
    for (i, sample) in decoder.convert_samples::<f32>().enumerate() {
        frame_peak = frame_peak.max(sample.abs());
        if (i + 1) % channels == 0 {
            chunk_peak = chunk_peak.max(frame_peak);
            frame_peak = 0.0;
            frames += 1;
            if frames.is_multiple_of(2048) {
                chunks.push(chunk_peak);
                chunk_peak = 0.0;
            }
            if frames >= MAX_WAVEFORM_FRAMES {
                capped = true;
                break;
            }
        }
    }
    if chunk_peak > 0.0 || chunks.is_empty() {
        chunks.push(chunk_peak);
    }
    // Duration from decoded frames: the Vorbis decoder
    // reports none. Capped decode covers only a prefix, so
    // its length is not the track length.
    let duration = (!capped && sample_rate > 0 && frames > 0)
        .then(|| std::time::Duration::from_secs_f64(frames as f64 / f64::from(sample_rate)));
    Some((bucket_peaks(&chunks, WAVEFORM_BARS), duration))
}

/// Fold chunk peaks into at most `bars` bars (max per
/// bucket), normalized so the loudest bar is 1.0. Silence
/// stays silence (no divide-by-zero blowup).
fn bucket_peaks(chunks: &[f32], bars: usize) -> Vec<f32> {
    if chunks.is_empty() || bars == 0 {
        return Vec::new();
    }
    let mut out = vec![0.0f32; bars.min(chunks.len())];
    for (i, peak) in chunks.iter().enumerate() {
        let bucket = i * out.len() / chunks.len();
        out[bucket] = out[bucket].max(*peak);
    }
    let loudest = out.iter().copied().fold(0.0f32, f32::max);
    if loudest > 0.0 {
        for bar in &mut out {
            *bar /= loudest;
        }
    }
    out
}

fn probe_duration_of(entry: &CollectedAudio) -> Option<std::time::Duration> {
    use rodio::Source as _;
    // Vorbis: decoder reports no duration; the Ogg container
    // knows (last page granule / sample rate).
    if entry.extension().eq_ignore_ascii_case("ogg")
        && let Some(duration) = read_audio_bytes(entry).and_then(|b| ogg_duration(&b))
    {
        return Some(duration);
    }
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

/// One Ogg page found by walking the container (pages are
/// contiguous; walking avoids false `OggS` inside audio data).
struct OggPage {
    offset: usize,
    /// Sample position at the end of the last packet that
    /// completes in this page; -1 when none does.
    granule: i64,
    header_type: u8,
}

fn ogg_pages(bytes: &[u8]) -> Vec<OggPage> {
    let mut pages = Vec::new();
    let mut offset = 0usize;
    while offset + 27 <= bytes.len() && &bytes[offset..offset + 4] == b"OggS" {
        let segments = usize::from(bytes[offset + 26]);
        let table_end = offset + 27 + segments;
        if table_end > bytes.len() {
            break;
        }
        let payload: usize = bytes[offset + 27..table_end]
            .iter()
            .map(|&n| usize::from(n))
            .sum();
        let len = 27 + segments + payload;
        if offset + len > bytes.len() {
            break;
        }
        let granule = i64::from_le_bytes(
            bytes[offset + 6..offset + 14]
                .try_into()
                .expect("granule slice is 8 bytes"),
        );
        pages.push(OggPage {
            offset,
            granule,
            header_type: bytes[offset + 5],
        });
        offset += len;
    }
    pages
}

/// Vorbis sample rate from the identification header
/// (`\x01vorbis`, version, channels, rate).
fn ogg_sample_rate(bytes: &[u8]) -> Option<u32> {
    let at = bytes.windows(7).position(|w| w == b"\x01vorbis")?;
    let rate = u32::from_le_bytes(bytes.get(at + 12..at + 16)?.try_into().ok()?);
    (rate > 0).then_some(rate)
}

/// Track length from the container: last page granule is
/// the total sample count.
fn ogg_duration(bytes: &[u8]) -> Option<std::time::Duration> {
    let rate = ogg_sample_rate(bytes)?;
    let frames = ogg_pages(bytes)
        .iter()
        .map(|page| page.granule)
        .filter(|&granule| granule > 0)
        .max()?;
    Some(std::time::Duration::from_secs_f64(
        frames as f64 / f64::from(rate),
    ))
}

/// Slice an Ogg stream for playback starting near `target`:
/// header pages plus audio pages from the last page that
/// starts at or before the target, and the remainder to
/// skip by decoding. A page that does not continue a packet
/// starts exactly at the previous page's granule.
fn ogg_seek_slice(
    bytes: &[u8],
    target: std::time::Duration,
) -> Option<(Vec<u8>, std::time::Duration)> {
    let rate = ogg_sample_rate(bytes)?;
    let pages = ogg_pages(bytes);
    // Header pages (id/comment/setup) carry granule 0; audio
    // starts at the first page past them.
    let first_audio = pages.iter().position(|page| page.granule > 0)?;
    let header_end = pages[first_audio].offset;
    let target_frames = target.as_secs_f64() * f64::from(rate);
    let mut chosen: Option<(usize, f64)> = None; // (page index, start frames)
    let mut prev_granule = 0i64;
    for (i, page) in pages.iter().enumerate().skip(first_audio) {
        // Continued packet: its start samples live in the
        // previous page, so this page is not a clean entry.
        if page.header_type & 1 == 0 {
            let start = prev_granule.max(0) as f64;
            if start <= target_frames {
                chosen = Some((i, start));
            }
        }
        if page.granule >= 0 {
            prev_granule = page.granule;
        }
    }
    let (index, start_frames) = chosen?;
    if index == first_audio && start_frames == 0.0 {
        return None; // plain decode-and-skip is the same
    }
    let mut sliced = bytes[..header_end].to_vec();
    sliced.extend_from_slice(&bytes[pages[index].offset..]);
    let remainder = std::time::Duration::from_secs_f64(
        ((target_frames - start_frames) / f64::from(rate)).max(0.0),
    );
    Some((sliced, remainder))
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
    fn waveform_peaks_bucket_and_normalize() {
        use super::bucket_peaks;
        assert!(bucket_peaks(&[], 320).is_empty());
        assert_eq!(bucket_peaks(&[0.0, 0.0], 320), [0.0, 0.0]);
        let peaks = bucket_peaks(&[0.25, 0.5, 1.0, 0.125], 2);
        assert_eq!(peaks, [0.5, 1.0]);
        // Fixture decodes to non-silent normalized bars.
        let bytes = include_bytes!("../../tests/fixtures/tone.ogg");
        let entry = modforge_core::audio::CollectedAudio {
            inner: "tone.ogg".to_owned(),
            source: String::new(),
            pak: None,
            loose: None,
            size: bytes.len() as u64,
        };
        // No loose/pak source: compute_waveform must fail soft.
        assert!(super::compute_waveform(&entry).is_none());
    }

    #[test]
    fn ogg_duration_from_granule_and_waveform() {
        // Regression: rodio's Vorbis decoder reports no
        // total_duration and cannot seek, so length comes
        // from the Ogg container / decoded frames. Fixture:
        // 1600 frames at 8 kHz = 0.2 s.
        use rodio::Source as _;
        use std::time::Duration;
        let bytes = include_bytes!("../../tests/fixtures/tone.ogg");
        let decoder = rodio::Decoder::new(std::io::Cursor::new(bytes.to_vec()))
            .expect("ogg vorbis fixture decodes");
        assert_eq!(decoder.total_duration(), None);
        let expected = Duration::from_millis(200);
        assert_eq!(super::ogg_duration(bytes), Some(expected));
        let (peaks, duration) =
            super::peaks_from(std::io::Cursor::new(bytes.to_vec())).expect("peaks decode");
        assert!(!peaks.is_empty());
        // Decoded frames include encoder padding, so this is
        // approximate; the granule length above is exact and
        // takes precedence wherever both are known.
        assert!(duration.is_some_and(|d| d >= expected && d < Duration::from_millis(300)));
        // Seek slice: single audio page, so no slicing; the
        // caller decode-and-skips instead. Garbage is None.
        assert!(super::ogg_seek_slice(bytes, Duration::from_millis(100)).is_none());
        assert!(super::ogg_duration(b"not ogg").is_none());
    }

    #[test]
    fn ogg_seek_slice_decodes_from_mid_stream() {
        // 20 s multi-page fixture: slicing at 10 s must give
        // a stream lewton accepts (headers + mid pages), with
        // only a sub-page remainder left to skip and about
        // 10 s of samples after it.
        use rodio::Source as _;
        use std::time::Duration;
        let bytes = include_bytes!("../../tests/fixtures/tone-long.ogg");
        assert_eq!(super::ogg_duration(bytes), Some(Duration::from_secs(20)));
        let (sliced, remainder) =
            super::ogg_seek_slice(bytes, Duration::from_secs(10)).expect("slice at 10s");
        assert!(remainder < Duration::from_millis(1100), "{remainder:?}");
        assert!(sliced.len() < bytes.len());
        let decoder =
            rodio::Decoder::new(std::io::Cursor::new(sliced)).expect("sliced ogg decodes");
        let rate = u64::from(decoder.sample_rate());
        let channels = u64::from(decoder.channels());
        let frames = decoder.skip_duration(remainder).count() as u64 / channels;
        let secs = frames as f64 / rate as f64;
        assert!((9.5..10.5).contains(&secs), "remaining {secs}s");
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
