//! Audio page: browse/play `.ogg`/`.wav` (plus listed,
//! not-playable `.bank` containers) from the game install
//! (Data + Localization voiceover), a mod folder, a folder,
//! or a single pak/file, and clone/extract preserving the
//! inner path. Same layout and loading rules as Files/ADB:
//! picking a source loads nothing, the Load button (or
//! Settings) does. Pak entries are indexed by name+size
//! only; bytes read on play/clone.

use super::{
    combo_value, detail_column_ui, ensure_filtered_parallel, kind_count, list_column_ui,
    list_selectable, list_width, mod_folder, muted_label, muted_small, pick_folder,
    truncated_label, vscroll_rows, App, BrowserKind, DurationProbe, JobMsg, PageSource, PathBuf,
    PendingFileWrite, ACCENT, LOAD_NOTE, MUTED,
};
use modforge_core::audio::{
    collect_audio, collect_audio_game, read_audio, AudioFilter, AudioSourceFilter, CollectedAudio,
};
use modforge_core::pak::Collected as _;

/// Seconds for the status line: `2`, `2.5`, never `2.50`.
fn trim_secs(secs: f32) -> String {
    let text = format!("{secs:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

impl App {
    /// Start duration probing for unknown rows in the
    /// current base-filter scope, when a length bound is
    /// active. Plain worker threads sharded by pak (one
    /// pak open per bounded chunk in core), batches land
    /// through `JobMsg::AudioDurations`. Deactivating the
    /// bound cancels: generation bump, in-flight cleared,
    /// probed durations kept for the next activation.
    fn maybe_probe_audio_durations(&mut self, base_indices: &[usize]) {
        if !self.audio.length_ui.filter().is_active() {
            if self.audio.probe_total > 0 || self.audio.probe_in_flight.iter().any(|f| *f) {
                self.audio.probe_generation = self.audio.probe_generation.wrapping_add(1);
                self.audio.probe_cancel.store(
                    self.audio.probe_generation,
                    std::sync::atomic::Ordering::Relaxed,
                );
                self.audio
                    .probe_in_flight
                    .iter_mut()
                    .for_each(|f| *f = false);
                self.audio.probe_done = 0;
                self.audio.probe_total = 0;
            }
            return;
        }
        if self.audio.durations.len() != self.audio.entries.len() {
            self.audio.reset_probe();
        }
        let scope: Vec<usize> = base_indices
            .iter()
            .copied()
            .filter(|&i| {
                self.audio.durations[i] == DurationProbe::Unknown && !self.audio.probe_in_flight[i]
            })
            .collect();
        if scope.is_empty() {
            return;
        }
        for &i in &scope {
            self.audio.probe_in_flight[i] = true;
        }
        self.audio.probe_total += scope.len();
        let generation = self.audio.probe_generation;
        // Shard whole paks across workers so no pak is
        // opened by two threads at once; loose rows ride
        // along as one group.
        let mut groups: Vec<Vec<(usize, CollectedAudio)>> = Vec::new();
        let mut group_keys: Vec<Option<PathBuf>> = Vec::new();
        for i in scope {
            let entry = &self.audio.entries[i];
            let key = entry.pak.clone();
            if let Some(at) = group_keys.iter().position(|k| *k == key) {
                groups[at].push((i, entry.clone()));
            } else {
                group_keys.push(key);
                groups.push(vec![(i, entry.clone())]);
            }
        }
        groups.sort_by_key(|group| std::cmp::Reverse(group.len()));
        let workers = std::thread::available_parallelism()
            .map_or(4, std::num::NonZeroUsize::get)
            .clamp(1, 8)
            .min(groups.len().max(1));
        let mut shards: Vec<Vec<(usize, CollectedAudio)>> = vec![Vec::new(); workers];
        for group in groups {
            let shard = shards
                .iter_mut()
                .min_by_key(|shard| shard.len())
                .expect("at least one shard");
            shard.extend(group);
        }
        for shard in shards.into_iter().filter(|shard| !shard.is_empty()) {
            let tx = self.tx.clone();
            let ctx = self.egui_ctx.clone();
            let cancel = std::sync::Arc::clone(&self.audio.probe_cancel);
            std::thread::spawn(move || {
                modforge_core::audio::probe_audio_durations(
                    &shard,
                    &|| cancel.load(std::sync::atomic::Ordering::Relaxed) != generation,
                    &mut |batch| {
                        let _ = tx.send(JobMsg::AudioDurations(generation, batch));
                        if let Some(ctx) = &ctx {
                            ctx.request_repaint();
                        }
                    },
                );
            });
        }
    }

    /// Status suffix while a length bound is active: the
    /// bounds, probe progress, and how many unknown rows
    /// the explicit choice is showing/hiding right now.
    fn audio_length_status(&self, base_indices: &[usize]) -> String {
        let ui_state = self.audio.length_ui;
        use std::fmt::Write as _;
        let mut text = String::from(" · length");
        if ui_state.min_secs > 0.0 {
            let _ = write!(text, " ≥{}s", trim_secs(ui_state.min_secs));
        }
        if ui_state.max_secs > 0.0 {
            let _ = write!(text, " ≤{}s", trim_secs(ui_state.max_secs));
        }
        if ui_state.min_secs > 0.0
            && ui_state.max_secs > 0.0
            && ui_state.min_secs > ui_state.max_secs
        {
            text.push_str(" (min > max: no known lengths match)");
        }
        if self.audio.probe_total > 0 && self.audio.probe_done < self.audio.probe_total {
            let _ = write!(
                text,
                " · probing {}/{}",
                self.audio.probe_done, self.audio.probe_total
            );
        }
        let unknown = base_indices
            .iter()
            .filter(|&&i| {
                self.audio
                    .durations
                    .get(i)
                    .copied()
                    .unwrap_or(DurationProbe::Unknown)
                    .duration()
                    .is_none()
            })
            .count();
        if unknown > 0 {
            let _ = write!(
                text,
                " · {unknown} unknown {}",
                if ui_state.include_unknown {
                    "shown"
                } else {
                    "hidden"
                }
            );
        }
        text
    }

    /// Status line with the length controls pinned right,
    /// always allocated (disabled unknown toggle while
    /// inactive) so the list top and search never move.
    /// Controls live here, not the toolbar: the toolbar row
    /// is already full at the minimum window width.
    fn audio_status_row(&mut self, ui: &mut egui::Ui, status: &str) {
        let active = self.audio.length_ui.filter().is_active();
        ui.horizontal(|ui| {
            let controls_width = 372.0;
            let status_width = (ui.available_width() - controls_width).max(60.0);
            ui.allocate_ui_with_layout(
                egui::vec2(status_width, 20.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(status).color(MUTED).size(12.0),
                        )
                        .wrap_mode(egui::TextWrapMode::Truncate),
                    )
                    .on_hover_text(status);
                },
            );
            ui.label(egui::RichText::new("Length").color(MUTED).size(12.0));
            ui.label(egui::RichText::new("≥").color(MUTED).size(12.0));
            ui.add_sized(
                [64.0, 20.0],
                egui::DragValue::new(&mut self.audio.length_ui.min_secs)
                    .range(0.0..=7200.0)
                    .speed(0.25)
                    .suffix(" s"),
            )
            .on_hover_text(
                "Minimum length in seconds (0 = any). Setting a bound probes                  durations of the rows the other filters show — pak entries                  are read in batches, nothing is probed before that.",
            );
            ui.label(egui::RichText::new("≤").color(MUTED).size(12.0));
            ui.add_sized(
                [64.0, 20.0],
                egui::DragValue::new(&mut self.audio.length_ui.max_secs)
                    .range(0.0..=7200.0)
                    .speed(0.25)
                    .suffix(" s"),
            )
            .on_hover_text("Maximum length in seconds (0 = any), inclusive.");
            ui.add_enabled(
                active,
                egui::Checkbox::new(&mut self.audio.length_ui.include_unknown, "Unknown"),
            )
            .on_hover_text(
                "Show rows whose length is unknown: .bank containers, files                  whose header would not parse, and rows not probed yet.                  Unchecked hides them while a length bound is set.",
            );
        });
        ui.add_space(8.0);
    }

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
                // Tight enough for a smooth progress bar and
                // for the hundredths in the time readout to
                // move in small steps.
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(50));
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
        let open = self.kind_toolbar_row(
            ui,
            BrowserKind::Audio,
            &super::KindToolbar {
                selector_id: "audio_mod",
                search_hint: "filter path",
                search_width: 180.0,
                search_id: "audio_search",
                file_filter: ("Audio", &["pak", "ogg", "wav", "bank"]),
            },
            |app, ui| {
                // Voice-language picker, derived from the
                // loaded rows (All when the source has no
                // voiceover). Filters localization rows only;
                // the Show picker scopes non-localization rows.
                let languages = app.audio.languages.clone();
                let selected = app.audio.language.map_or("All", |lang| lang.display_name());
                combo_value(
                    ui,
                    "audio_language",
                    "Language",
                    selected,
                    &mut app.audio.language,
                    std::iter::once((None, "All")).chain(
                        languages
                            .iter()
                            .map(|lang| (Some(*lang), lang.display_name())),
                    ),
                );
                combo_value(
                    ui,
                    "audio_source_filter",
                    "Show",
                    app.audio.source_filter.label(),
                    &mut app.audio.source_filter,
                    [
                        AudioSourceFilter::All,
                        AudioSourceFilter::Localization,
                        AudioSourceFilter::NonLocalization,
                    ]
                    .into_iter()
                    .map(|filter| (filter, filter.label())),
                );
                // Right of the pickers, always allocated
                // (disabled when idle) so nothing moves.
                let playing = app.audio.sink.as_ref().is_some_and(|s| !s.empty());
                if ui
                    .add_enabled(playing, egui::Button::new("■ Stop"))
                    .clicked()
                {
                    app.stop_audio();
                }
            },
        );
        if let Some(path) = open {
            self.enqueue_load(crate::app::QueuedLoad::kind(
                BrowserKind::Audio,
                PageSource::Custom(path),
            ));
        }
        let length = self.audio.length_ui.filter();
        let base_filter = AudioFilter {
            language: self.audio.language,
            source: self.audio.source_filter,
            length: Default::default(),
        };
        let filter = AudioFilter {
            length,
            ..base_filter
        };
        let search = self.browser.kinds[BrowserKind::Audio].list.search.clone();
        let filter_key = (search.clone(), base_filter);
        ensure_filtered_parallel(
            &mut self.audio.filter_cache,
            &filter_key,
            &self.audio.entries,
            |entry| base_filter.matches(entry, &search, None),
        );
        let base_indices: super::IndexRows = self
            .audio
            .filter_cache
            .as_ref()
            .map_or_else(|| std::sync::Arc::from([]), |(_, indices)| indices.clone());
        // Length probing is deliberate: it starts only when
        // a bound is set, scoped to rows the other filters
        // show. Never on load or page open.
        self.maybe_probe_audio_durations(&base_indices);
        let indices: super::IndexRows = if length.is_active() {
            let key = (search.clone(), filter, self.audio.durations_version);
            if self
                .audio
                .length_cache
                .as_ref()
                .is_none_or(|(cached, _)| *cached != key)
            {
                let durations = &self.audio.durations;
                let filtered: Vec<usize> = base_indices
                    .iter()
                    .copied()
                    .filter(|&i| {
                        length.matches(
                            durations
                                .get(i)
                                .copied()
                                .unwrap_or(DurationProbe::Unknown)
                                .duration(),
                        )
                    })
                    .collect();
                self.audio.length_cache = Some((key, filtered.into()));
            }
            self.audio
                .length_cache
                .as_ref()
                .map_or_else(|| std::sync::Arc::from([]), |(_, indices)| indices.clone())
        } else {
            base_indices.clone()
        };

        let list_height = self.browser_list_height();
        let loaded = self.kind_load_state(BrowserKind::Audio).is_loaded();
        let pointed = self.browser.kinds[BrowserKind::Audio].list.pointed.clone();
        let mut status = self.kind_status_text(
            loaded,
            &pointed,
            &self.audio.source_label,
            self.audio.loaded_source.as_ref(),
            &kind_count(indices.len(), self.audio.entries.len(), "audio files"),
            false,
        );
        if length.is_active() {
            status.push_str(&self.audio_length_status(&base_indices));
        }
        self.audio_status_row(ui, &status);
        let (mut select, enter) = if loaded {
            let selected = self.selected_index(BrowserKind::Audio);
            self.list_key_step(key, &indices, selected, "audio_list", 24.0, list_height)
        } else {
            (None, false)
        };
        let keyboard_select = select.is_some();
        let mut play: Option<usize> = None;
        let mut load_clicked = false;
        let scroll = self.take_list_scroll("audio_list");
        let mut visible = 0..0;
        // Same two-column layout as Files/ADB: fixed 42% list,
        // detail fills the rest.
        ui.horizontal_top(|ui| {
            let list_width = list_width(ui);
            // Leave room for the play button + trailing
            // source/size label so rows never exceed the fixed
            // list width (scrollbar stays put).
            list_column_ui(ui, list_width, |ui| {
                let entries = &self.audio.entries;
                let selected = self.selected_index(BrowserKind::Audio);
                let playing = &self.audio.playing;
                let indices: &[usize] = &indices;
                if self.list_load_prompt(
                    ui,
                    self.kind_load_state(BrowserKind::Audio).is_loaded(),
                    &crate::app::QueuedLoad::kind(
                        BrowserKind::Audio,
                        self.browser.kinds[BrowserKind::Audio].list.pointed.clone(),
                    ),
                    "Load audio",
                    LOAD_NOTE,
                    indices.is_empty(),
                    self.audio.entries.len(),
                    "audio files",
                ) {
                    load_clicked = true;
                }
                let row_count = if self.kind_load_state(BrowserKind::Audio).is_loaded() {
                    indices.len()
                } else {
                    0
                };
                vscroll_rows(
                    ui,
                    "audio_list",
                    list_height,
                    scroll,
                    24.0,
                    row_count,
                    &mut visible,
                    |ui, range| {
                        for &idx in &indices[range] {
                            let entry = &entries[idx];
                            ui.horizontal(|ui| {
                                // One location String per row, reused
                                // for the playing check and the hover
                                // (was formatted twice).
                                let location = entry.location();
                                let is_playing = playing.as_deref() == Some(location.as_str());
                                // .bank rows list/clone but never
                                // play: disabled button, explained
                                // on hover, no decode attempt.
                                let playable = entry.playable();
                                if ui
                                    .add_enabled(
                                        playable,
                                        egui::Button::new(if is_playing { "♪" } else { "▶" }),
                                    )
                                    .on_hover_text(if playable {
                                        "Play"
                                    } else {
                                        "FMOD bank — not playable (UiSound events live inside); clone/extract works"
                                    })
                                    .clicked()
                                {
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
                                let source = format!(
                                    "{} · {}",
                                    entry.source,
                                    modforge_core::util::human_bytes(entry.size)
                                );
                                truncated_label(
                                    ui,
                                    &source,
                                    150.0,
                                    egui::FontId::proportional(11.0),
                                    MUTED,
                                )
                                .on_hover_text(source);
                            });
                        }
                    },
                );
            });
            ui.separator();
            detail_column_ui(ui, "audio_detail_scroll", |ui| {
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
            self.enqueue_load(crate::app::QueuedLoad::kind(BrowserKind::Audio, source));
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
        if entry.playable() {
            self.audio_player_bar(ui, &entry);
        } else {
            muted_label(
                ui,
                "FMOD bank — not playable. UiSound events live inside banks like this; clone/extract copies it byte-exact.",
            );
        }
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
                .on_hover_text(format!("Copy to <mod>/{}", entry.mod_clone_rel()))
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
            entry.pak_entry_inner().to_owned(),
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
                duration.map_or_else(|| "--:--.--".to_owned(), format_time)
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
                if entry.playable()
                    && !self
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

    /// Load audio for the selector source: base game
    /// (Data + Localization voiceover), or the selected
    /// mod's folder (loose + its paks, Localization included).
    pub fn load_audio_source(&mut self, source: &PageSource) {
        self.browser.kinds[BrowserKind::Audio].list.pending_source = Some(source.clone());
        if matches!(source, PageSource::BaseGame) {
            let game_dir = self
                .forge
                .as_ref()
                .map(|forge| forge.user_config.game_dir.clone())
                .unwrap_or_default();
            if game_dir.trim().is_empty() {
                self.warn("No game directory configured (Settings).".to_owned());
                return;
            }
            let label = format!("{game_dir}/Data + Localization");
            self.load_audio_from(PathBuf::from(game_dir), label, true);
        } else if let Some((path, label)) = self.resolve_load_source(source) {
            self.load_audio_from(path, label, false);
        }
    }

    pub fn load_audio_from(&mut self, path: PathBuf, label: String, game_root: bool) {
        let list = &mut self.browser.kinds[BrowserKind::Audio].list;
        super::take_pending_source(&mut list.pending_source, &mut list.pointed, false, true);
        // loaded_source is set when the result lands (payload
        // carries the source): marking it here stranded the
        // page loaded-but-empty when spawn was busy-refused.
        let source = self.browser.kinds[BrowserKind::Audio].list.pointed.clone();
        let held = if game_root {
            None
        } else {
            self.held_snapshot(&source)
        };
        crate::jobs::spawn_gated!(self, self.audio.load_gate, source, |token, tx| {
            let (entries, mut skipped) = if game_root {
                collect_audio_game(&path)
            } else {
                collect_audio(&path)
            };
            let entries = match &held {
                Some(snap) => {
                    if !path.exists() {
                        skipped = 0;
                    }
                    modforge_core::held_kinds::merge_held_audio(entries, snap)
                }
                None => entries,
            };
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
        // Voiceover clones under <mod>/Localization/,
        // everything else under <mod>/Data/ (core routing).
        let rel = entry.mod_clone_rel();
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let Some(m) = forge.mods.get(mod_index) else {
            return;
        };
        let base = mod_folder(&forge.user_config.game_dir, &m.id);
        let done = format!("Cloned {rel} into mod {}", m.id);
        self.write_audio_preserving(base, rel, &entry, done);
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
        let rel = entry.extract_rel();
        let done = format!("Extracted {rel} to {}", dir.display());
        self.write_audio_preserving(dir, rel, &entry, done);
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
        self.write_or_confirm(PendingFileWrite::single(base, inner, bytes, done_message));
    }

    pub(super) fn play_audio(&mut self, entry: &CollectedAudio) {
        self.play_audio_at(entry, std::time::Duration::ZERO, false);
    }

    /// Play `entry` from `start` (recreate-and-skip seek for
    /// formats rodio cannot seek, i.e. Vorbis). For Ogg the
    /// skip is mostly done by slicing at a page boundary, so
    /// only the remainder of one page is decoded-and-dropped.
    fn play_audio_at(&mut self, entry: &CollectedAudio, start: std::time::Duration, paused: bool) {
        if !entry.playable() {
            // .bank rows: explained in the detail pane, never
            // a decode attempt or error toast.
            return;
        }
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

/// `m:ss.cc`, or `h:mm:ss.cc` past an hour. Hundredths
/// always: short sounds (a UI click, a 0.4 s voice line)
/// otherwise read `0:00 / 0:00` for their whole life.
/// Rounded to the nearest hundredth, carry included, so
/// the total shown is the track length, not its floor.
fn format_time(duration: std::time::Duration) -> String {
    let hundredths = (duration.as_micros() + 5_000) / 10_000;
    let (h, m, s, cs) = (
        hundredths / 360_000,
        (hundredths % 360_000) / 6_000,
        (hundredths % 6_000) / 100,
        hundredths % 100,
    );
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{cs:02}")
    } else {
        format!("{m}:{s:02}.{cs:02}")
    }
}

/// Bar fraction to seek target, clamped into the track.
fn seek_target(total: std::time::Duration, frac: f32) -> std::time::Duration {
    total.mul_f32(frac.clamp(0.0, 1.0))
}

/// Peak bars for the waveform: stream-decode the file,
/// keep the max amplitude per chunk of frames, then fold
/// chunks into `WAVEFORM_BARS` normalized bars. Chunk
/// size adapts to the decoded length (`PeakChunks`), so
/// a short sound gets as many bars as a long track
/// instead of one bar per 2048 frames. Bounded: decoding
/// stops at `MAX_WAVEFORM_FRAMES` (about 35 minutes at
/// 48 kHz), so a huge file cannot pin the worker; bars
/// then cover the decoded prefix.
const WAVEFORM_BARS: usize = 320;
const MAX_WAVEFORM_FRAMES: u64 = 100_000_000;
/// Chunk peaks kept while decoding. At the cap, pairs
/// merge (max wins) and the chunk size doubles, so a
/// long track ends up chunked exactly as the old fixed
/// 2048-frame scheme did (100M frames / 2048 < cap),
/// while anything under ~1.4 s at 48 kHz keeps one chunk
/// per frame and buckets into the full bar count.
const MAX_PEAK_CHUNKS: usize = 65_536;

/// Streaming peak chunks with adaptive resolution: one
/// frame per chunk at first, doubling the chunk size
/// (merging pairs, max preserved) whenever the chunk
/// count hits `MAX_PEAK_CHUNKS`. Memory stays bounded
/// however long the track, and short clips keep fine
/// enough peaks to fill the waveform width.
struct PeakChunks {
    chunks: Vec<f32>,
    chunk_frames: u64,
    in_chunk: u64,
    chunk_peak: f32,
}

impl PeakChunks {
    const fn new() -> Self {
        Self {
            chunks: Vec::new(),
            chunk_frames: 1,
            in_chunk: 0,
            chunk_peak: 0.0,
        }
    }

    fn push_frame(&mut self, peak: f32) {
        self.chunk_peak = self.chunk_peak.max(peak);
        self.in_chunk += 1;
        if self.in_chunk >= self.chunk_frames {
            self.chunks.push(self.chunk_peak);
            self.chunk_peak = 0.0;
            self.in_chunk = 0;
            if self.chunks.len() >= MAX_PEAK_CHUNKS {
                let merged: Vec<f32> = self
                    .chunks
                    .chunks(2)
                    .map(|pair| pair.iter().copied().fold(0.0f32, f32::max))
                    .collect();
                self.chunks = merged;
                self.chunk_frames *= 2;
            }
        }
    }

    /// Flush the trailing partial chunk (a short clip's
    /// tail is real audio, silence included). No frames
    /// at all stays empty: no waveform, plain track.
    fn finish(mut self) -> Vec<f32> {
        if self.in_chunk > 0 {
            self.chunks.push(self.chunk_peak);
        }
        self.chunks
    }
}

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
    let mut peaks = PeakChunks::new();
    let mut frame_peak = 0.0f32;
    let mut frames = 0u64;
    let mut capped = false;
    for (i, sample) in decoder.convert_samples::<f32>().enumerate() {
        frame_peak = frame_peak.max(sample.abs());
        if (i + 1) % channels == 0 {
            peaks.push_frame(frame_peak);
            frame_peak = 0.0;
            frames += 1;
            if frames >= MAX_WAVEFORM_FRAMES {
                capped = true;
                break;
            }
        }
    }
    let chunks = peaks.finish();
    // Duration from decoded frames: the Vorbis decoder
    // reports none. Capped decode covers only a prefix, so
    // its length is not the track length.
    let duration = (!capped && sample_rate > 0 && frames > 0)
        .then(|| std::time::Duration::from_secs_f64(frames as f64 / f64::from(sample_rate)));
    Some((bucket_peaks(&chunks, WAVEFORM_BARS), duration))
}

/// Fold chunk peaks into exactly `bars` bars, normalized
/// so the loudest bar is 1.0. More chunks than bars: max
/// per bucket, as before. Fewer chunks than bars (a clip
/// shorter than the bar count in frames): each chunk
/// repeats across its share of bars — the same stepwise
/// shape a wide bar would draw, subdivided to fill the
/// width. Silence stays silence (no divide-by-zero).
fn bucket_peaks(chunks: &[f32], bars: usize) -> Vec<f32> {
    if chunks.is_empty() || bars == 0 {
        return Vec::new();
    }
    let mut out = vec![0.0f32; bars];
    if chunks.len() >= bars {
        for (i, peak) in chunks.iter().enumerate() {
            let bucket = i * bars / chunks.len();
            out[bucket] = out[bucket].max(*peak);
        }
    } else {
        for (bar, slot) in out.iter_mut().enumerate() {
            *slot = chunks[bar * chunks.len() / bars];
        }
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
        && let Some(duration) =
            read_audio_bytes(entry).and_then(|b| modforge_core::audio::ogg_duration(&b))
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

/// Slice an Ogg stream for playback starting near `target`:
/// header pages plus audio pages from the last page that
/// starts at or before the target, and the remainder to
/// skip by decoding. A page that does not continue a packet
/// starts exactly at the previous page's granule.
fn ogg_seek_slice(
    bytes: &[u8],
    target: std::time::Duration,
) -> Option<(Vec<u8>, std::time::Duration)> {
    let rate = modforge_core::audio::ogg_sample_rate(bytes)?;
    let pages = modforge_core::audio::ogg_pages(bytes);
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
mod tests;
