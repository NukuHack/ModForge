//! Page UIs (Home, Mods, Browser kinds, Merge, Config,
//! Settings, …) and the per-kind Browser state they share.

use crate::app::{
    open_in_file_manager, App, BrowserKind, BundleIds, ConfirmAction, ConvertOffer, FilesTarget,
    GameRunningGate, IncompleteLoadGate, JobMsg, LangTypeFilter, LoadQueueState, ModCheckOffer,
    Modal, Page, QueuedLoad, UnloadTarget, ACCENT, DANGER, MUTED, SUCCESS, SURFACE, TEXT, TITLEBAR,
    WARNING,
};
use modforge_core::cfg;
use modforge_core::language::Language;
use modforge_core::model::{ItemEntry, ModData, ModItem, LANG_ATTR_HINTS};
use modforge_core::mods::{
    author_name_problem, game_dir_problems, generate_mod_id, invalid_mod_ids, is_user_mod,
    mod_id_valid, starting_inventory_read, starting_inventory_write, trash_list, trash_move,
    trash_restore, write_mod_order, LoadoutSlot, Loadouts,
};
use modforge_core::paths::{mod_folder, mods_dir};
use modforge_core::services::{
    check_mod_items, export_as_plan, export_mod_as, icon_rgba_by_id, load_mod_metadata,
    manifest_lossy_warnings, write_manifest, ExportOptions,
};
use std::path::PathBuf;

mod adb;
mod archive;
mod audio;
pub mod browser;
mod config;
mod conflicts;
mod entry_page;
mod files;
mod items;
mod lang;
mod loadouts;
mod materials;
mod merge;
mod mods;
mod recipe;
mod scripts;
mod settings;
mod skin;
mod textures;
mod widgets;

pub use config::ConfigPageCtx;
use files::{RawActions, RawSection, RowRawRequest, RowResolve};
pub use recipe::RecipeState;

pub use widgets::{
    attr_rows, card, cfg_badge, combo_value, cumulative_offsets, danger_button,
    danger_button_sized, detail_column_ui, ensure_filtered, ensure_filtered_parallel, entity_form,
    flattened_rows, form_row, form_text_toggle, grid_row, header, icon_small_button, kind_controls,
    kind_count, kind_status_line, kind_warning_line, language_selector, list_column_ui, list_key,
    list_selectable, list_selectable_font, list_width, load_prompt, loading_placeholder,
    muted_label, muted_small, page_header, page_header_with_action, path_edit_row,
    path_pick_button, pick_file, pick_folder, primary_button, primary_button_sized, related_row,
    removable_list, search_field, section_label, selectable_text_label, stepped_pos,
    text_buffer_ui, truncate_ellipsis, truncated_label, undo_redo_buttons, vscroll, vscroll_min,
    vscroll_rows, warning_line, wide_text, ListKey, PathPick, TextBuffer, CFG_RED, LOAD_NOTE,
};
use widgets::{
    cfg_badge_if, cfg_comment_field, cfg_doc_hash, cfg_duplicate_badge, cfg_format_number,
    cfg_line_has_issue, cfg_line_matches, cfg_numeric_step, cfg_text_field, copy_button,
    dropped_files, filled_frame, fnv_hash, radio_pair, related_section, sized_button,
    small_hover_button, special_hover_button,
};

#[derive(Default, Clone)]
pub struct ModForm {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub created_on: String,
    pub description: String,
    pub modifies_level: bool,
    pub supported: Vec<String>,
    /// Carried manifest tree (unknown elements/attrs),
    /// copied from the mod and replaced by each valid
    /// text-mode parse: a text edit's unknowns survive
    /// switching back to the form and the form save.
    pub manifest_tree: Option<modforge_core::xml::XmlNode>,
    /// Trivia backing for `manifest_tree`'s document
    /// (stage 4), carried like the tree; not content, so
    /// `PartialEq` ignores it.
    pub manifest_trivia: Option<modforge_core::xml::trivia::TypedTrivia>,
    /// Text-mode buffer; `Some` = text mode (form hidden,
    /// fields/tree hold the last valid parse). Invalid
    /// text blocks switch-back/save/export with the text
    /// intact, like the other typed editors.
    pub text: Option<TextBuffer>,
}

impl PartialEq for ModForm {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.name == other.name
            && self.author == other.author
            && self.version == other.version
            && self.created_on == other.created_on
            && self.description == other.description
            && self.modifies_level == other.modifies_level
            && self.supported == other.supported
            && self.manifest_tree == other.manifest_tree
            && self.text == other.text
    }
}

impl ModForm {
    pub(crate) fn from_mod(m: &ModData) -> Self {
        ModForm {
            id: m.id.clone(),
            name: m.name.clone(),
            author: m.author.clone(),
            version: m.mod_version.clone(),
            created_on: m.created_on.clone(),
            description: m.description.clone(),
            modifies_level: m.modifies_level,
            supported: m.supports_game_versions.clone(),
            manifest_tree: m.manifest_tree.clone(),
            manifest_trivia: m.manifest_trivia.clone(),
            text: None,
        }
    }
    /// Fieldwise compare without rebuilding a form (the
    /// close guard ran this every frame, cloning 6 strings).
    /// Unknown manifest content counts too (a text edit
    /// that only touched unknowns is dirty), as does
    /// invalid text (unsaved work exists even when the
    /// last valid parse matches the stored mod).
    #[allow(
        clippy::suspicious_operation_groupings,
        reason = "form fields are renamed vs ModData (version/mod_version)"
    )]
    pub(crate) fn matches(&self, m: &ModData) -> bool {
        self.id == m.id
            && self.name == m.name
            && self.author == m.author
            && self.version == m.mod_version
            && self.created_on == m.created_on
            && self.description == m.description
            && self.modifies_level == m.modifies_level
            && self.supported == m.supports_game_versions
            && self.text_error().is_none()
            && modforge_core::services::manifest_unknowns_equal(
                self.manifest_tree.as_ref(),
                m.manifest_tree.as_ref(),
            )
    }
    fn apply(&self, m: &mut ModData) {
        m.id.clone_from(&self.id);
        m.name.clone_from(&self.name);
        m.author.clone_from(&self.author);
        m.mod_version.clone_from(&self.version);
        m.created_on.clone_from(&self.created_on);
        m.description.clone_from(&self.description);
        m.modifies_level = self.modifies_level;
        m.supports_game_versions = self
            .supported
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        m.manifest_tree.clone_from(&self.manifest_tree);
        m.manifest_trivia.clone_from(&self.manifest_trivia);
    }
    /// Fields + carried tree as a bare model, for
    /// rendering the text-mode seed without cloning the
    /// stored mod's pools.
    pub(crate) fn manifest_model(&self) -> ModData {
        let mut model = ModData::default();
        self.apply(&mut model);
        model
    }
    /// The blocking error when text mode holds invalid XML.
    pub(crate) fn text_error(&self) -> Option<&str> {
        self.text.as_ref().and_then(|b| b.error.as_deref())
    }
    /// Re-parse the text buffer into the form after an
    /// edit. Valid: fields/tree follow the parsed
    /// manifest (unknowns included), lossy shapes warn
    /// inline. Invalid: fields/tree keep the last valid
    /// parse, error shows inline, dirty via `matches`.
    pub(crate) fn sync_from_text(&mut self) {
        let Some(buffer) = &mut self.text else {
            return;
        };
        match modforge_core::services::manifest_from_xml_text(&buffer.text) {
            Ok(parsed) => {
                buffer.error = None;
                buffer.warnings = parsed.warnings;
                let m = parsed.mod_data;
                self.id = m.id;
                self.name = m.name;
                self.author = m.author;
                self.version = m.mod_version;
                self.created_on = m.created_on;
                self.description = m.description;
                self.modifies_level = m.modifies_level;
                self.supported = m.supports_game_versions;
                self.manifest_tree = m.manifest_tree;
                self.manifest_trivia = m.manifest_trivia;
            }
            Err(e) => {
                buffer.error = Some(e);
                buffer.warnings.clear();
            }
        }
    }
}

/// Source+generation token carried by every load job result.
/// A landing result applies only while its token is still the
/// gate's current one: a newer load for the same kind, or an
/// unload, supersedes it, so a stale collect can never land
/// over newer state or resurrect an unloaded kind (the source
/// alone could not tell two loads of the same source apart,
/// e.g. Load-all then Open-folder on the same mod).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadToken<S> {
    generation: u64,
    pub source: S,
}

/// Load lifecycle gate for one kind (see [`LoadToken`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadGate<S> {
    generation: u64,
    loading: Option<LoadToken<S>>,
}

impl<S> Default for LoadGate<S> {
    fn default() -> Self {
        LoadGate {
            generation: 0,
            loading: None,
        }
    }
}

impl<S: Clone + PartialEq> LoadGate<S> {
    /// Start a load: mint its token, superseding any in-flight
    /// one. Returns the token plus the superseded one, which
    /// [`Self::refused`] restores when the spawn is busy-refused
    /// (the in-flight load is still the current one then).
    pub fn begin(&mut self, source: S) -> (LoadToken<S>, Option<LoadToken<S>>) {
        self.generation = self.generation.wrapping_add(1);
        let token = LoadToken {
            generation: self.generation,
            source,
        };
        let previous = self.loading.replace(token.clone());
        (token, previous)
    }

    /// The spawn was refused: restore the superseded token so
    /// the load actually running can still land.
    pub fn refused(&mut self, token: &LoadToken<S>, previous: Option<LoadToken<S>>) {
        if self.loading.as_ref() == Some(token) {
            self.loading = previous;
        }
    }

    /// Combined-job variant of [`Self::refused`]: the token
    /// moved into the refused closure, but nothing else touched
    /// the gate since `begin` in the same call, so restoring
    /// the previous token unconditionally is exact.
    pub fn restore_previous(&mut self, previous: Option<LoadToken<S>>) {
        self.loading = previous;
    }

    /// A result landed: true (and the gate clears) only when
    /// `token` is still current. Stale results are dropped by
    /// the caller without touching state or toasting success.
    pub fn accept(&mut self, token: &LoadToken<S>) -> bool {
        if self.loading.as_ref() == Some(token) {
            self.loading = None;
            true
        } else {
            false
        }
    }

    /// Unload: any in-flight result for this kind is stale.
    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.loading = None;
    }

    pub const fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Source of the in-flight load, if any (for derived
    /// `LoadState`).
    pub fn loading_source(&self) -> Option<&S> {
        self.loading.as_ref().map(|token| &token.source)
    }

    /// Remap the in-flight token's source after a mod rescan,
    /// like `loaded_source`: indices must not point at a
    /// different mod when the result lands.
    pub fn remap(&mut self, map: impl Fn(S) -> S) {
        if let Some(token) = &mut self.loading {
            token.source = map(token.source.clone());
        }
    }
}

/// One combined kind collect for the two multi-kind loads
/// (Browser **Load all kinds** and Settings startup
/// auto-load): same collectors, same landing messages, one
/// job because `spawn_job` is single-flight. Callers keep
/// their own gates and dirty guards — a token here means
/// "this kind loads", `None` leaves that kind untouched —
/// so per-kind state ownership is not blurred. Files and
/// Textures share one index collect (independent states,
/// cloned entries) when both load.
pub struct KindCollect {
    pub root: PathBuf,
    pub label: String,
    pub files: Option<LoadToken<PageSource>>,
    pub textures: Option<LoadToken<PageSource>>,
    pub materials: Option<LoadToken<PageSource>>,
    pub adb: Option<LoadToken<PageSource>>,
    pub audio: Option<LoadToken<PageSource>>,
    /// Base-game audio collects Data + Localization from the
    /// game root, not the shared `root` (Data): voiceover
    /// lives outside Data. `None` = collect `root` as-is
    /// (mod folder / custom path).
    pub audio_game_dir: Option<PathBuf>,
    /// Held bytes when the source is a full-loaded mod:
    /// kinds list from memory whatever disk no longer has.
    pub held: Option<modforge_core::held_kinds::HeldSnapshot>,
    /// (token, folder, mod id, include entities)
    pub scripts: Option<(LoadToken<PageSource>, PathBuf, String, bool)>,
}

impl KindCollect {
    pub fn run(self, tx: &std::sync::mpsc::Sender<JobMsg>) {
        let Self {
            root,
            label,
            files,
            textures,
            materials,
            adb,
            audio,
            audio_game_dir,
            held,
            scripts,
        } = self;
        if files.is_some() || textures.is_some() {
            let (entries, mut skipped) = modforge_core::files::collect_file_index(&root);
            let entries = match &held {
                Some(snap) => {
                    if !root.exists() {
                        skipped = 0;
                    }
                    modforge_core::held_kinds::merge_held_files(entries, snap)
                }
                None => entries,
            };
            if let Some(token) = files {
                let _ = tx.send(JobMsg::FilesLoaded(
                    FilesTarget::Shared,
                    token,
                    label.clone(),
                    entries.clone(),
                    skipped,
                    None,
                ));
            }
            if let Some(token) = textures {
                let _ = tx.send(JobMsg::FilesLoaded(
                    FilesTarget::Textures,
                    token,
                    label.clone(),
                    entries,
                    skipped,
                    None,
                ));
            }
        }
        if let Some(token) = materials {
            let (entries, mut skipped) = modforge_core::material::collect_materials(&root);
            let entries = match &held {
                Some(snap) => {
                    if !root.exists() {
                        skipped = 0;
                    }
                    let (entries, held_skipped) =
                        modforge_core::held_kinds::merge_held_materials(entries, snap);
                    skipped += held_skipped;
                    entries
                }
                None => entries,
            };
            let _ = tx.send(JobMsg::MaterialsLoaded(
                token,
                label.clone(),
                entries.into_iter().map(MaterialEntryState::new).collect(),
                skipped,
                None,
            ));
        }
        if let Some(token) = adb {
            let (entries, mut skipped) = modforge_core::adb::collect_adbs(&root);
            let entries = match &held {
                Some(snap) => {
                    if !root.exists() {
                        skipped = 0;
                    }
                    let (entries, held_skipped) =
                        modforge_core::held_kinds::merge_held_adbs(entries, snap);
                    skipped += held_skipped;
                    entries
                }
                None => entries,
            };
            let _ = tx.send(JobMsg::AdbLoaded(
                token,
                label.clone(),
                entries.into_iter().map(AdbEntryState::new).collect(),
                skipped,
                None,
            ));
        }
        if let Some(token) = audio {
            let (entries, mut skipped) = match &audio_game_dir {
                Some(game_dir) => modforge_core::audio::collect_audio_game(game_dir),
                None => modforge_core::audio::collect_audio(&root),
            };
            let entries = match &held {
                Some(snap) => {
                    if !root.exists() {
                        skipped = 0;
                    }
                    modforge_core::held_kinds::merge_held_audio(entries, snap)
                }
                None => entries,
            };
            let _ = tx.send(JobMsg::AudioLoaded(token, label, entries, skipped));
        }
        if let Some((token, folder, mod_id, include_entities)) = scripts {
            let payload = scripts::collect_scripts_payload(
                &folder,
                token,
                &mod_id,
                include_entities,
                held.as_ref(),
            );
            let _ = tx.send(JobMsg::ScriptsLoaded(Box::new(payload)));
        }
    }
}

/// Apply a parked selector source when a load starts: while
/// dirty and unconfirmed it stays parked (cancelling the
/// discard confirm keeps the selector on the loaded source).
pub fn take_pending_source(
    pending: &mut Option<PageSource>,
    source: &mut PageSource,
    dirty: bool,
    discard_confirmed: bool,
) {
    if let Some(parked) = pending.take() {
        if dirty && !discard_confirmed {
            *pending = Some(parked);
        } else {
            *source = parked;
        }
    }
}

/// Audio filter cache: key + filtered row indices.
pub type AudioFilterKey = ((String, modforge_core::audio::AudioFilter), IndexRows);

/// Length-filter inputs on the Audio status row: min/max
/// seconds (0 = open bound) plus the explicit unknown
/// choice. Unknown shows by default — hiding unprobed
/// rows silently would make the list lie while probing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioLengthUi {
    pub min_secs: f32,
    pub max_secs: f32,
    pub include_unknown: bool,
}

impl Default for AudioLengthUi {
    fn default() -> Self {
        Self {
            min_secs: 0.0,
            max_secs: 0.0,
            include_unknown: true,
        }
    }
}

impl AudioLengthUi {
    #[must_use]
    pub fn filter(&self) -> modforge_core::audio::AudioLengthFilter {
        let bound = |secs: f32| (secs > 0.0).then(|| std::time::Duration::from_secs_f32(secs));
        modforge_core::audio::AudioLengthFilter {
            min: bound(self.min_secs),
            max: bound(self.max_secs),
            include_unknown: self.include_unknown,
        }
    }
}

/// Probed duration of one audio row, parallel to entries.
/// `Unknown` = not probed yet (probing starts only when a
/// length bound is set — never on load/page open);
/// `Unprobeable` = `.bank` or a header that would not
/// parse. Both are "unknown" to the length filter; the
/// split keeps the status counts honest about what is
/// still coming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DurationProbe {
    #[default]
    Unknown,
    Known(std::time::Duration),
    Unprobeable,
}

impl DurationProbe {
    #[must_use]
    pub const fn duration(self) -> Option<std::time::Duration> {
        match self {
            DurationProbe::Known(duration) => Some(duration),
            DurationProbe::Unknown | DurationProbe::Unprobeable => None,
        }
    }
}

#[derive(Default)]
pub struct AudioState {
    /// Source entries loaded from; pointed/pending/search/
    /// selection live in `browser.kinds[Audio].list`.
    pub loaded_source: Option<PageSource>,
    pub load_gate: LoadGate<PageSource>,
    pub entries: Vec<modforge_core::audio::CollectedAudio>,
    /// Voice-language picker (`None` = All): filters
    /// localization rows only, non-localization rows follow
    /// `source_filter`. Reset to All when a load has no such
    /// language; kept across kind switches like search.
    pub language: Option<Language>,
    /// Languages present in the loaded entries, derived on
    /// load for the picker (never a hardcoded list).
    pub languages: Vec<Language>,
    /// Origin scope picker: All / only localization / only
    /// non-localization.
    pub source_filter: modforge_core::audio::AudioSourceFilter,
    /// Filtered row indices, keyed by (search, language,
    /// source scope); cleared when the entry list is replaced.
    pub filter_cache: Option<AudioFilterKey>,
    /// Length-filter inputs (status row).
    pub length_ui: AudioLengthUi,
    /// Length-filtered indices over the base cache, keyed
    /// by (search, full filter, durations version) so a
    /// landing probe batch refilters only this stage.
    pub length_cache: Option<((String, modforge_core::audio::AudioFilter, u64), IndexRows)>,
    /// Probed durations parallel to `entries`.
    pub durations: Vec<DurationProbe>,
    /// Bumped per landing probe batch; part of the length
    /// cache key.
    pub durations_version: u64,
    /// Rows a probe worker owns right now, parallel to
    /// `entries` (scope changes spawn only the rest).
    pub probe_in_flight: Vec<bool>,
    /// Probe generation: bumped on load/unload/length
    /// deactivation; workers and landing batches from an
    /// older generation are dropped.
    pub probe_generation: u64,
    pub probe_cancel: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// Progress of the current length activation.
    pub probe_done: usize,
    pub probe_total: usize,
    pub source_label: String,
    /// Clone destination mod (None = not chosen yet).
    pub clone_mod: Option<usize>,
    /// Location (`source:inner`) of the file playing now.
    pub playing: Option<String>,
    /// Total length of the playing track, if the decoder
    /// reported one.
    pub duration: Option<std::time::Duration>,
    /// Probed length of the selected file, keyed by location
    /// so re-renders don't re-decode the header.
    pub probe: Option<(String, Option<std::time::Duration>)>,
    /// Progress-bar scrub position (0..=1) while dragging;
    /// the seek lands on release.
    pub scrub: Option<f32>,
    /// Waveform peak bars (0..=1) for the selected file,
    /// keyed by location; computed in a worker thread.
    pub waveform: Option<(String, Vec<f32>, Option<std::time::Duration>)>,
    /// Playback position offset after a recreate-and-skip
    /// seek (Vorbis cannot seek): elapsed = offset + sink pos.
    pub position_offset: std::time::Duration,
    /// Location a waveform decode is running for, so
    /// re-renders don't spawn duplicates and stale results
    /// for a deselected file are dropped.
    pub waveform_pending: Option<String>,
    pub stream: Option<rodio::OutputStream>,
    pub sink: Option<rodio::Sink>,
}

impl AudioState {
    /// Drop all probed durations and cancel in-flight
    /// probe workers (load/unload): rows start unknown,
    /// `.bank` rows unprobeable. Length inputs are the
    /// caller's choice (kept across loads, reset on
    /// unload like the other pickers).
    pub fn reset_probe(&mut self) {
        self.probe_generation = self.probe_generation.wrapping_add(1);
        self.probe_cancel
            .store(self.probe_generation, std::sync::atomic::Ordering::Relaxed);
        self.durations = self
            .entries
            .iter()
            .map(|entry| {
                if entry.playable() {
                    DurationProbe::Unknown
                } else {
                    DurationProbe::Unprobeable
                }
            })
            .collect();
        self.probe_in_flight = vec![false; self.entries.len()];
        self.durations_version = self.durations_version.wrapping_add(1);
        self.probe_done = 0;
        self.probe_total = 0;
        self.length_cache = None;
    }
}

/// One loaded kind entry plus editor bookkeeping, shared by
/// Materials and ADB (they were twin structs with twin impls):
/// baseline serialized on the collect worker so selecting
/// never serializes on the click frame, dirty cached and
/// recomputed only on edit/save (serializing per repaint
/// taxed the frame at base-game scale).
pub trait EntryDoc: modforge_core::pak::Collected {
    fn serialize_doc(&self) -> String;
    /// Edited-save bytes when the document carries its
    /// trivia (original encoding/BOM/layout patched, no
    /// header injection or blank-line stripping); `None`
    /// writes `serialize_doc` through `write_xml` as before.
    fn serialize_bytes_doc(&self) -> Option<Vec<u8>> {
        None
    }
    /// Loose file editable in place (`None` = inside a pak).
    fn loose_path(&self) -> Option<&std::path::Path> {
        modforge_core::pak::Collected::loose(self)
    }
    /// Inner path, for the Save-as default file name.
    fn inner_path(&self) -> &str {
        modforge_core::pak::Collected::inner(self)
    }
    /// Adopt a Save-as destination as the loose file.
    fn set_loose_path(&mut self, path: PathBuf);
    /// Original bytes, for unedited save-as/clone verbatim.
    fn read_raw(&self) -> modforge_core::error::Result<Vec<u8>> {
        modforge_core::pak::Collected::read_raw(self)
    }
    /// This entry as the Files index row the raw section
    /// renders (same file its list selected).
    fn indexed_file(&self) -> modforge_core::files::IndexedFile {
        let mut file = modforge_core::files::IndexedFile::from_parts(
            modforge_core::pak::Collected::pak(self).map(std::path::Path::to_path_buf),
            modforge_core::pak::Collected::source(self).to_owned(),
            modforge_core::pak::Collected::inner(self).to_owned(),
            modforge_core::pak::Collected::size(self),
            modforge_core::pak::Collected::loose(self).map(std::path::Path::to_path_buf),
        );
        file.held = modforge_core::pak::Collected::held(self);
        file
    }
    /// What a reserializing save drops/moves vs the original
    /// bytes; cleared once such a save lands (the new file
    /// is canonical).
    fn lossy_warnings(&self) -> &[String];
    fn clear_lossy(&mut self);
    /// Novel shapes vs the known-shape registry. Cached by
    /// `EntryState` (detail panes used to re-walk the whole
    /// tree every frame); refreshed on save.
    fn novel_shapes(&self) -> Vec<String>;
    /// Replace the typed document from text-mode XML.
    /// Ok = lossy-shape warnings; Err = display-ready
    /// parse error (document untouched).
    fn replace_from_text(&mut self, text: &str) -> Result<Vec<String>, String>;
    /// Alloc-free search match; runs only on search change
    /// (filtered indices are cached).
    fn matches_search(&self, needle: &str) -> bool;
}

impl EntryDoc for modforge_core::material::CollectedMaterial {
    fn serialize_doc(&self) -> String {
        self.file.serialize()
    }
    fn serialize_bytes_doc(&self) -> Option<Vec<u8>> {
        self.file
            .preserves_trivia()
            .then(|| self.file.serialize_bytes())
    }
    fn set_loose_path(&mut self, path: PathBuf) {
        self.loose = Some(path);
        self.pak = None;
    }
    fn lossy_warnings(&self) -> &[String] {
        &self.lossy
    }
    fn clear_lossy(&mut self) {
        self.lossy.clear();
    }
    fn novel_shapes(&self) -> Vec<String> {
        self.file.novel_shapes()
    }
    fn replace_from_text(&mut self, text: &str) -> Result<Vec<String>, String> {
        let (file, warnings) = modforge_core::material::MaterialFile::parse_str_detailed(text)
            .map_err(|e| e.to_string())?;
        self.file = file;
        self.lossy.clone_from(&warnings);
        Ok(warnings)
    }
    fn matches_search(&self, needle: &str) -> bool {
        use modforge_core::util::contains_ignore_case;
        if needle.is_empty()
            || contains_ignore_case(&self.inner, needle)
            || contains_ignore_case(&self.source, needle)
        {
            return true;
        }
        self.file.materials().any(|m| {
            [m.name(), m.shader(), m.surface_type()]
                .into_iter()
                .flatten()
                .any(|v| contains_ignore_case(v, needle))
        }) || self
            .file
            .texture_files()
            .any(|t| contains_ignore_case(t, needle))
    }
}

impl EntryDoc for modforge_core::adb::CollectedAdb {
    fn serialize_doc(&self) -> String {
        self.db.serialize()
    }
    fn serialize_bytes_doc(&self) -> Option<Vec<u8>> {
        self.db
            .preserves_trivia()
            .then(|| self.db.serialize_bytes())
    }
    fn set_loose_path(&mut self, path: PathBuf) {
        self.loose = Some(path);
        self.pak = None;
    }
    fn lossy_warnings(&self) -> &[String] {
        &self.lossy
    }
    fn clear_lossy(&mut self) {
        self.lossy.clear();
    }
    fn novel_shapes(&self) -> Vec<String> {
        self.db.novel_shapes()
    }
    fn replace_from_text(&mut self, text: &str) -> Result<Vec<String>, String> {
        let (db, warnings) =
            modforge_core::adb::AnimDb::parse_str_detailed(text).map_err(|e| e.to_string())?;
        self.db = db;
        self.lossy.clone_from(&warnings);
        Ok(warnings)
    }
    fn matches_search(&self, needle: &str) -> bool {
        use modforge_core::util::contains_ignore_case;
        needle.is_empty()
            || contains_ignore_case(&self.inner, needle)
            || contains_ignore_case(&self.source, needle)
            || self
                .db
                .groups()
                .any(|g| contains_ignore_case(&g.id, needle))
            || self
                .db
                .animation_names()
                .any(|n| contains_ignore_case(n, needle))
    }
}

pub struct EntryState<T: EntryDoc> {
    pub collected: T,
    pub saved_text: Option<String>,
    pub cached_dirty: bool,
    /// Text-mode buffer for this entry; `Some` = text
    /// mode (typed form hidden, document holds the last
    /// valid parse). Per entry, so switching selection
    /// keeps each entry's mode/text where it was.
    pub text: Option<TextBuffer>,
    /// Novel shapes, computed on first detail view (and
    /// dropped after a save so the next view recomputes):
    /// loading thousands of entries must not serialize and
    /// shape-scan every one when only the selected entry is
    /// ever shown. Same for `saved_text`, which
    /// `ensure_saved_text` takes before the first edit.
    pub novel: Option<Vec<String>>,
}

pub type MaterialEntryState = EntryState<modforge_core::material::CollectedMaterial>;
pub type AdbEntryState = EntryState<modforge_core::adb::CollectedAdb>;

impl<T: EntryDoc> EntryState<T> {
    pub const fn new(collected: T) -> Self {
        EntryState {
            collected,
            saved_text: None,
            cached_dirty: false,
            text: None,
            novel: None,
        }
    }
    /// Novel shapes for the detail pane, computed once per
    /// load/save cycle.
    pub fn novel_shapes(&mut self) -> &[String] {
        self.novel
            .get_or_insert_with(|| self.collected.novel_shapes())
    }
    pub fn matches_search(&self, needle: &str) -> bool {
        self.collected.matches_search(needle)
    }
    pub const fn dirty(&self) -> bool {
        self.cached_dirty
    }
    /// Baseline for dirty checks, taken before the first edit
    /// can happen (detail render calls this first).
    pub fn ensure_saved_text(&mut self) {
        if self.saved_text.is_none() {
            self.saved_text = Some(self.collected.serialize_doc());
        }
    }
    pub fn recompute_dirty(&mut self) {
        self.cached_dirty = self
            .saved_text
            .as_ref()
            .is_some_and(|saved| self.collected.serialize_doc() != *saved)
            || self.text_error().is_some();
    }
    /// Blocking text-mode parse error, when present.
    pub fn text_error(&self) -> Option<&str> {
        self.text.as_ref().and_then(|b| b.error.as_deref())
    }
}

/// The state every typed-entry Browser kind (Materials, ADB)
/// shares: loaded entries, load gate, filter cache, dirty flag.
/// Kind-specific extras (draft fields, clone target, sub-material
/// index) stay on the kind's own state struct, which derefs to
/// this so `state.entries` etc. keep working.
pub struct EntryPane<Doc: EntryDoc> {
    pub loaded_source: Option<PageSource>,
    pub load_gate: LoadGate<PageSource>,
    pub entries: Vec<EntryState<Doc>>,
    pub filter_cache: Option<(String, IndexRows)>,
    pub source_label: String,
    /// Cached dirty flag (serializing every entry per frame to
    /// derive it would tax the frame at base-game scale).
    pub dirty: bool,
    /// Bumped whenever entry content may have changed
    /// (typed/text edit, load landing, unload): cache keys
    /// that derive from entries (texture back-links)
    /// include it, so a same-source reload or an edit
    /// cannot serve a stale index.
    pub generation: u64,
}

impl<Doc: EntryDoc> Default for EntryPane<Doc> {
    fn default() -> Self {
        Self {
            loaded_source: None,
            load_gate: LoadGate::default(),
            entries: Vec::new(),
            filter_cache: None,
            source_label: String::new(),
            dirty: false,
            generation: 0,
        }
    }
}

impl<Doc: EntryDoc> EntryPane<Doc> {
    pub fn refresh_dirty(&mut self) {
        self.dirty = self.entries.iter().any(|e| e.cached_dirty);
    }
    /// A typed edit landed on entry `selected`: recompute
    /// its dirty flag, the pane flag, and drop the filter
    /// cache (search haystacks may have changed).
    pub fn mark_changed(&mut self, selected: usize) {
        if let Some(entry) = self.entries.get_mut(selected) {
            entry.recompute_dirty();
        }
        self.refresh_dirty();
        self.filter_cache = None;
        self.generation = self.generation.wrapping_add(1);
    }
    /// Fingerprint of the dirty state a load would discard
    /// (dirty entries + the shared raw detail), captured
    /// when the user confirms the discard: the landing load
    /// applies only if this still matches, so edits made
    /// while loading are kept. `None` = nothing dirty.
    pub fn dirty_fingerprint(&self, prefix: &str, files: &FilesState) -> Option<String> {
        let mut parts: Vec<String> = self
            .entries
            .iter()
            .filter(|e| e.cached_dirty)
            .map(|e| {
                format!(
                    "{prefix}:\0{}\0{}",
                    e.collected.serialize_doc(),
                    e.text.as_ref().map_or("", |b| b.text.as_str())
                )
            })
            .collect();
        if let Some(detail) = files.dirty_fingerprint() {
            parts.push(detail);
        }
        (!parts.is_empty()).then(|| parts.join("\0"))
    }
}

/// Outcome of a Materials/ADB entry save, for the caller's
/// toast + dirty refresh (the two pages' save/save-as were
/// twins differing only in wording and dialog filter).
pub enum EntrySave {
    /// Nothing to do (no selection, or already clean).
    Idle,
    /// Inside a pak: caller warns with its own wording.
    PakOnly,
    /// Written; `lossy` names what the reserialize dropped/
    /// moved (empty for an unedited raw-bytes save-as).
    Saved {
        path: PathBuf,
        lossy: Vec<String>,
    },
    Failed(PathBuf, String),
}

impl EntrySave {
    /// Toast wording shared by the Materials/ADB save sites.
    pub fn saved_message(path: &std::path::Path, lossy: &[String]) -> String {
        if lossy.is_empty() {
            format!("Saved {}", path.display())
        } else {
            format!(
                "Saved {} — resave dropped/moved: {}",
                path.display(),
                lossy.join(", ")
            )
        }
    }
}

impl<T: EntryDoc> EntryState<T> {
    /// Ctrl+S / Save: write the loose file in place. A failed
    /// write leaves the entry dirty (baseline untouched), so
    /// the edit is never silently marked saved.
    pub fn save_loose(&mut self) -> EntrySave {
        let Some(path) = self
            .collected
            .loose_path()
            .map(std::path::Path::to_path_buf)
        else {
            return EntrySave::PakOnly;
        };
        if !self.cached_dirty {
            return EntrySave::Idle;
        }
        let text = self.collected.serialize_doc();
        let written = match self.collected.serialize_bytes_doc() {
            Some(bytes) => modforge_core::util::write_atomic(&path, &bytes),
            None => modforge_core::util::write_xml(&text, &path),
        };
        match written {
            Ok(()) => {
                self.saved_text = Some(text);
                self.cached_dirty = false;
                let lossy = self.collected.lossy_warnings().to_vec();
                self.collected.clear_lossy();
                self.novel = None;
                EntrySave::Saved { path, lossy }
            }
            Err(e) => EntrySave::Failed(path, e.to_string()),
        }
    }

    /// Save as…: write a loose copy and adopt it as the
    /// entry's file (further saves go there, entry clean).
    pub fn save_as(&mut self, path: PathBuf) -> EntrySave {
        // Unedited: raw bytes verbatim, no reserialize (a
        // reserialize would drop comments/layout silently).
        let raw = if self.cached_dirty {
            None
        } else {
            match EntryDoc::read_raw(&self.collected) {
                Ok(bytes) => Some(bytes),
                Err(e) => return EntrySave::Failed(path, e.to_string()),
            }
        };
        let text = self.collected.serialize_doc();
        let written = match &raw {
            Some(bytes) => modforge_core::util::write_atomic(&path, bytes),
            None => match self.collected.serialize_bytes_doc() {
                Some(bytes) => modforge_core::util::write_atomic(&path, &bytes),
                None => modforge_core::util::write_xml(&text, &path),
            },
        };
        match written {
            Ok(()) => {
                self.collected.set_loose_path(path.clone());
                self.saved_text = Some(text);
                self.cached_dirty = false;
                // Raw-bytes save-as keeps the original shapes
                // (and their warning for a later edited save);
                // a reserializing one reports and clears them.
                let lossy = if raw.is_some() {
                    Vec::new()
                } else {
                    let lossy = self.collected.lossy_warnings().to_vec();
                    self.collected.clear_lossy();
                    lossy
                };
                self.novel = None;
                EntrySave::Saved { path, lossy }
            }
            Err(e) => EntrySave::Failed(path, e.to_string()),
        }
    }
}

/// Source for the Materials/Files/ADB/Audio pages: base game
/// Data, one mod's folder, or a folder/pak/file the user
/// opened directly. One type, four aliases — they were
/// identical enums with identical impls. `Custom` matters:
/// an opened pak used to be stamped with whatever the
/// selector said (usually BaseGame), so relation jumps and
/// Settings treated its entries as base-game data.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum PageSource {
    #[default]
    BaseGame,
    Mod(usize),
    Custom(PathBuf),
}

impl PageSource {
    /// Remap a mod index after a rescan; a vanished mod falls
    /// back to base game instead of pointing at another mod.
    pub fn remapped(self, remap: impl Fn(Option<usize>) -> Option<usize>) -> Self {
        match self {
            PageSource::Mod(index) => {
                remap(Some(index)).map_or(PageSource::BaseGame, PageSource::Mod)
            }
            other => other,
        }
    }
    pub const fn mod_index(&self) -> Option<usize> {
        match self {
            PageSource::Mod(index) => Some(*index),
            PageSource::BaseGame | PageSource::Custom(_) => None,
        }
    }
    /// Selector label for a custom source (its path), so the
    /// combo never claims "Base game" over an opened pak.
    pub fn custom_label(&self) -> Option<String> {
        match self {
            PageSource::Custom(path) => Some(path.display().to_string()),
            _ => None,
        }
    }
    pub const fn from_mod_index(index: Option<usize>) -> Self {
        match index {
            Some(index) => PageSource::Mod(index),
            None => PageSource::BaseGame,
        }
    }
}

/// Resolve a page source to (collect root, label): base
/// game Data, a mod folder, or the opened custom path.
/// None = no game dir configured or the mod vanished.
/// The four kinds each had this match copied out.
pub fn page_source_path(
    forge: &modforge_core::services::Forge,
    source: &PageSource,
) -> Option<(PathBuf, String)> {
    let game_dir = &forge.user_config.game_dir;
    match source {
        PageSource::Custom(path) => Some((path.clone(), path.display().to_string())),
        PageSource::BaseGame if !game_dir.trim().is_empty() => Some((
            modforge_core::paths::data_dir(game_dir),
            format!("{game_dir}/Data"),
        )),
        PageSource::Mod(index) if !game_dir.trim().is_empty() => {
            let m = forge.mods.get(*index)?;
            Some((mod_folder(game_dir, &m.id), format!("mod {}", m.id)))
        }
        _ => None,
    }
}

#[derive(Default)]
pub struct MaterialsState {
    pub pane: EntryPane<modforge_core::material::CollectedMaterial>,
    /// 0 = root material, 1.. = sub-materials.
    pub material_index: usize,
    pub new_attr_name: String,
    pub new_attr_value: String,
    pub new_param_name: String,
    pub new_param_value: String,
}

impl std::ops::Deref for MaterialsState {
    type Target = EntryPane<modforge_core::material::CollectedMaterial>;
    fn deref(&self) -> &Self::Target {
        &self.pane
    }
}
impl std::ops::DerefMut for MaterialsState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.pane
    }
}
impl MaterialsState {
    pub fn dirty_fingerprint(&self, files: &FilesState) -> Option<String> {
        self.pane.dirty_fingerprint("material", files)
    }
}

/// What the Files detail pane shows for the selected file.
pub enum FilePreview {
    /// Decoded text (capped; `truncated` notes the cap).
    Text { text: String, truncated: bool },
    /// Binary: hex dump of the first `loaded` bytes; more can
    /// be paged in with the Load-next button.
    Hex { text: String, loaded: usize },
    /// Too large to read for preview, or unreadable.
    Note(String),
}

/// Selected-file detail: preview plus, for XML, the editable
/// document and its dirty baseline.
pub struct FileDetail {
    pub preview: FilePreview,
    pub xml: Option<modforge_core::files::GenericXml>,
    pub novel: Vec<String>,
    pub saved_text: Option<String>,
    pub dirty: bool,
    pub show_raw: bool,
    /// Raw-section text-mode buffer (`show_raw` = text
    /// mode); `xml` holds the last valid parse while the
    /// buffer is invalid, and save/clone/extract block.
    pub text: Option<TextBuffer>,
    /// Hex-only raw section (Lua script: the text editor
    /// above is the text view, so raw is hex). A detail
    /// built hex-only must not serve a normal raw section
    /// for the same file, or vice versa.
    pub hex_only: bool,
    /// `.gfx` / `.bk2` header metadata (read-only; the
    /// preview stays the hex dump below it).
    pub movie: Option<modforge_core::movie::MovieMeta>,
    /// `CrCh` chunk-table metadata for the model/animation
    /// family (read-only; payloads are not decoded).
    pub crch: Option<modforge_core::crch::CrchMeta>,
    /// Honest recognized-but-not-decoded binary note
    /// (`.cax` geometry cache, `.bai`): shown above the
    /// raw hex, never a fake parse.
    pub binary_note: Option<String>,
}

/// A clone/extract write parked behind the overwrite
/// confirm. One or more files: a split-DDS set clones as a
/// unit, so the confirm covers the whole set and nothing is
/// written until it is answered.
pub struct PendingFileWrite {
    pub base: PathBuf,
    pub files: Vec<(String, Vec<u8>)>,
    pub done_message: String,
}

impl PendingFileWrite {
    pub fn single(base: PathBuf, inner: String, bytes: Vec<u8>, done_message: String) -> Self {
        PendingFileWrite {
            base,
            files: vec![(inner, bytes)],
            done_message,
        }
    }

    /// First target that already exists, if any.
    pub fn existing_target(&self) -> Option<PathBuf> {
        self.files.iter().find_map(|(inner, _)| {
            let target = self
                .base
                .join(modforge_core::paths::canonical_inner_path(inner));
            target.exists().then_some(target)
        })
    }

    /// `Ok(false)` = a target exists and `overwrite` is
    /// false (nothing written; the GUI confirms first).
    pub fn write_all(&self, overwrite: bool) -> modforge_core::error::Result<bool> {
        // Preflighted set write: a blocked member fails before
        // the first file lands (no half-cloned split-DDS set).
        modforge_core::files::write_preserving_set(&self.base, &self.files, overwrite)
    }

    /// Confirmed-overwrite run: Ok = success toast text,
    /// Err = error toast text.
    pub fn run(self) -> Result<String, String> {
        match self.write_all(true) {
            Ok(_) => Ok(self.done_message),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// A model GLB export parked behind the overwrite confirm
/// (Browser Files Export GLB… / Open in Blender).
pub struct PendingModelExport {
    pub target: FilesTarget,
    pub entry: modforge_core::files::IndexedFile,
    pub output: PathBuf,
    pub open_blender: bool,
}

/// Translated labels for the mod selector combo.
pub struct ModSelectorLabels {
    pub mod_label: String,
    pub base_game: String,
    pub not_found: String,
}

/// The mod selector combo itself, free-standing so the kind
/// toolbar can borrow the mod list and a kind's state
/// disjointly. Returns true when an entry was clicked
/// (picking "Base game" over a Custom source changes
/// nothing in `value`, so callers need the click itself).
fn mod_selector_ui(
    ui: &mut egui::Ui,
    mods: &[ModData],
    labels: &ModSelectorLabels,
    id: &str,
    value: &mut Option<usize>,
    include_base: bool,
    custom_label: Option<&str>,
) -> bool {
    let current = custom_label.unwrap_or_else(|| {
        value
            .and_then(|i| mods.get(i))
            .map_or(labels.base_game.as_str(), ModData::title)
    });
    // Explicit label before the combo: egui renders a
    // ComboBox's own label AFTER the button, so "Mod:" looked
    // like it belonged to the next selector on the row.
    let label = ui.label(&labels.mod_label);
    let mut clicked = false;
    egui::ComboBox::from_id_salt(id)
        .selected_text(current)
        .show_ui(ui, |ui| {
            if include_base
                && ui
                    .selectable_value(value, None, labels.base_game.as_str())
                    .clicked()
            {
                clicked = true;
            }
            if mods.is_empty() {
                ui.label(&labels.not_found);
            }
            for (i, m) in mods.iter().enumerate() {
                if ui.selectable_value(value, Some(i), m.title()).clicked() {
                    clicked = true;
                }
            }
        })
        .response
        .labelled_by(label.id);
    clicked
}

/// Per-kind labels/ids for [`kind_toolbar`].
pub struct KindToolbar<'a> {
    pub selector_id: &'a str,
    pub search_hint: &'a str,
    pub search_width: f32,
    pub search_id: &'a str,
    pub file_filter: (&'a str, &'a [&'a str]),
}

/// The shared kind toolbar prefix: source selector, Open
/// folder…, Open pak/file…, search field — identical in
/// Materials/Files/ADB/Audio apart from ids, hints,
/// widths and the file filter. Kind-specific controls
/// render after it in the same row; an opened folder/file
/// is returned for the caller to load (pending source is
/// already parked, exactly as the copies did). Selector
/// only picks the source; loading is the Load button in
/// the list area (or Settings). The click matters:
/// picking Base game over a Custom source leaves the
/// mod index at None.
fn kind_toolbar(
    ui: &mut egui::Ui,
    mods: &[ModData],
    labels: &ModSelectorLabels,
    source: &mut PageSource,
    pending_source: &mut Option<PageSource>,
    search: &mut String,
    spec: &KindToolbar<'_>,
) -> Option<PathBuf> {
    let mut mod_index = source.mod_index();
    let custom = source.custom_label();
    if mod_selector_ui(
        ui,
        mods,
        labels,
        spec.selector_id,
        &mut mod_index,
        true,
        custom.as_deref(),
    ) {
        *source = PageSource::from_mod_index(mod_index);
    }
    let folder = ui
        .button("Open folder…")
        .clicked()
        .then(pick_folder)
        .flatten();
    let file = ui
        .button("Open pak/file…")
        .clicked()
        .then(|| pick_file(spec.file_filter.0, spec.file_filter.1))
        .flatten();
    let open = file.or(folder);
    if let Some(path) = &open {
        *pending_source = Some(PageSource::Custom(path.clone()));
    }
    search_field(
        ui,
        search,
        spec.search_hint,
        spec.search_width,
        Some(spec.search_id),
    );
    open
}

impl App {
    /// Held bytes for a mod source (full-loaded mods only:
    /// a metadata mod holds nothing, and Browser kind
    /// loads do not full-load it — Load all kinds does).
    pub fn held_snapshot(
        &self,
        source: &PageSource,
    ) -> Option<modforge_core::held_kinds::HeldSnapshot> {
        let index = source.mod_index()?;
        let m = self.forge.as_ref()?.mods.get(index)?;
        let snap = modforge_core::held_kinds::HeldSnapshot::of(m);
        (!snap.is_empty()).then_some(snap)
    }

    /// Resolve a kind selector source to its collect root,
    /// warning once when no game directory is configured (the
    /// four kinds' `load_*_source` each copied this match).
    pub fn resolve_load_source(&mut self, source: &PageSource) -> Option<(PathBuf, String)> {
        let forge = self.forge.as_ref()?;
        match page_source_path(forge, source) {
            Some(resolved) => Some(resolved),
            None if forge.user_config.game_dir.trim().is_empty() => {
                self.warn("No game directory configured (Settings).".to_owned());
                None
            }
            None => None,
        }
    }

    /// The one clone/extract write path (Files/Textures set,
    /// ADB, Audio): write now when no target exists; park
    /// the payload in `pending_write` and ask first when
    /// one does. The attempt comes first, so a blocked
    /// target (folder/symlink in the way) errors at once
    /// instead of behind a confirm that would fail anyway,
    /// and the confirm names the canonical target actually
    /// written. A split-DDS set confirms as a whole.
    pub fn write_or_confirm(&mut self, pending: PendingFileWrite) {
        match pending.write_all(false) {
            Ok(true) => self.success(pending.done_message),
            Ok(false) => {
                let existing = pending
                    .existing_target()
                    .unwrap_or_else(|| pending.base.clone());
                let count = pending.files.len();
                self.pending_write = Some(pending);
                self.confirm(
                    "Overwrite existing file?".to_owned(),
                    if count > 1 {
                        format!(
                            "{} already exists. Overwrite the whole set ({count} files)?",
                            existing.display()
                        )
                    } else {
                        format!("{} already exists. Overwrite it?", existing.display())
                    },
                    ConfirmAction::OverwriteFile,
                );
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    /// Finish the confirmed pending write, if any.
    pub fn run_pending_write(&mut self) {
        if let Some(pending) = self.pending_write.take() {
            match pending.run() {
                Ok(done) => self.success(done),
                Err(e) => self.error(e),
            }
        }
    }
}

/// Filtered index rows, shared by refcount: cloning the
/// ~1M-row subset Vec per search keystroke was the slow
/// Files/Textures search.
pub type IndexRows = std::sync::Arc<[usize]>;

/// Collapsed Textures rows, shared by refcount like
/// [`IndexRows`].
pub type TextureRows = std::sync::Arc<[modforge_core::files::TextureSetRow]>;

#[derive(Default)]
pub struct FilesState {
    /// Source index loaded from; pointed/pending/search/
    /// type filter/selection live in kind `ListState`s.
    pub loaded_source: Option<PageSource>,
    pub load_gate: LoadGate<PageSource>,
    pub entries: Vec<modforge_core::files::IndexedFile>,
    pub filter_cache: Option<((String, String), IndexRows)>,
    pub source_label: String,
    pub detail: Option<FileDetail>,
    /// Entry `detail` belongs to: the raw detail of a
    /// kind (Materials/ADB/Audio/Scripts) shares this slot, so
    /// the Files detail must not render another kind's file —
    /// and Ctrl+S must write to this entry, never to whatever
    /// the Files list happens to have selected.
    pub detail_entry: Option<modforge_core::files::IndexedFile>,
    /// Location a preview/detail parse is running for on a
    /// worker; detail pane shows the loading placeholder and
    /// stale results are dropped.
    pub detail_pending: Option<String>,
    /// Type-filtered index subset, cached by type text so
    /// search keystrokes scan only that subset (Textures
    /// preset over the full ~1M index was the slow search).
    pub type_cache: Option<(String, IndexRows)>,
    /// Textures kind only: filtered rows collapsed to one
    /// per split set, cached by the same (search, type)
    /// key as `filter_cache` — collapsing per frame over
    /// the texture subset would tax every keystroke frame.
    /// Representative indices ride beside the rows: the
    /// list renders representatives, and rebuilding that
    /// Vec from the rows every frame was pure churn.
    pub texture_rows_cache: Option<((String, String), (TextureRows, IndexRows))>,
    /// Textures kind only: set count of the type subset,
    /// cached by type text (the status total counts sets,
    /// not parts).
    pub texture_total_cache: Option<(String, usize)>,
    /// Split-DDS clone set for one entry location, cached:
    /// the raw-parts list and the texture-replace row ask
    /// for it every frame, and `clone_set` scans the whole
    /// ~1M-entry index. Invalidated where `entries` is
    /// replaced (load landing) or cleared (Settings unload)
    /// — the only two production mutations of `entries`.
    pub clone_set_cache: Option<(String, std::sync::Arc<[modforge_core::files::IndexedFile]>)>,
    /// Clone destination mod (None = not chosen yet).
    pub clone_mod: Option<usize>,
    /// Textures replace: manual profile override
    /// (`None` = by destination suffix), output shape and
    /// separate-gloss companion reading.
    pub tex_profile: Option<modforge_core::image::FormatProfile>,
    pub tex_shape: modforge_core::tex::replace::SetShape,
    pub tex_separate_gloss: bool,
    /// Textures bulk-export image format.
    pub tex_export_format: modforge_core::tex::convert::ImageFormat,
    /// Add-attribute / add-element drafts keyed by element path.
    pub drafts: std::collections::HashMap<String, (String, String)>,
    /// Hex preview page size in KB (shared across files/clicks;
    /// 0 = not yet initialized to the default).
    pub hex_chunk_kb: usize,
}

impl FilesState {
    /// Cached [`modforge_core::files::clone_set`] for
    /// `entry`, keyed by its location (compared without
    /// building the string on a hit).
    pub fn cached_clone_set(
        &mut self,
        entry: &modforge_core::files::IndexedFile,
    ) -> std::sync::Arc<[modforge_core::files::IndexedFile]> {
        if self
            .clone_set_cache
            .as_ref()
            .is_none_or(|(location, _)| !entry.location_eq(location))
        {
            let set: std::sync::Arc<[modforge_core::files::IndexedFile]> =
                modforge_core::files::clone_set(&self.entries, entry).into();
            self.clone_set_cache = Some((entry.location(), set));
        }
        let (_, set) = self
            .clone_set_cache
            .as_ref()
            .expect("clone set cache just filled");
        std::sync::Arc::clone(set)
    }
    pub fn dirty(&self) -> bool {
        self.detail.as_ref().is_some_and(|d| d.dirty)
    }
    /// See `MaterialsState::dirty_fingerprint`.
    pub fn dirty_fingerprint(&self) -> Option<String> {
        let detail = self.detail.as_ref().filter(|d| d.dirty)?;
        let text = detail
            .xml
            .as_ref()
            .map(modforge_core::files::GenericXml::serialize)
            .or_else(|| detail.saved_text.clone())
            .unwrap_or_default();
        Some(format!("detail:\0{text}"))
    }
}

#[derive(Default)]
pub struct AdbState {
    pub pane: EntryPane<modforge_core::adb::CollectedAdb>,
    pub new_attr_name: String,
    pub new_attr_value: String,
    /// Clone destination mod (None = not chosen yet).
    pub clone_mod: Option<usize>,
}

impl std::ops::Deref for AdbState {
    type Target = EntryPane<modforge_core::adb::CollectedAdb>;
    fn deref(&self) -> &Self::Target {
        &self.pane
    }
}
impl std::ops::DerefMut for AdbState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.pane
    }
}
impl AdbState {
    pub fn dirty_fingerprint(&self, files: &FilesState) -> Option<String> {
        self.pane.dirty_fingerprint("adb", files)
    }
}

#[derive(Default)]
pub struct SkinState {
    pub input: String,
    pub output: String,
    pub groups: [bool; 8],
    pub current: Option<String>,
}

/// Per-`.adb`-diff merge-page cache, built once at Analyze:
/// counts/columns were rescanned per frame, the shown-entry
/// list re-filtered with a hash lookup per entry, and row
/// heights keyed by hashing every shown title/summary/label
/// per frame (the hashing was itself the rescan).
pub struct MergeDiffCache {
    pub auto: usize,
    pub conflicts: usize,
    /// (mod_index, width) per present mod, as `adb_columns`.
    pub columns: Vec<(usize, f32)>,
    /// Shown entry indices, keyed by (choices generation,
    /// show-auto): a pick can unhide an auto entry.
    pub shown: Option<(u64, bool, std::sync::Arc<[usize]>)>,
    /// Lazily filled row height per entry (token galley
    /// layout only for entries actually shown once).
    pub heights: Vec<Option<f32>>,
}

/// Everything the merge plan view needs that only changes
/// with the plan (or, where noted, the choices), computed
/// once at Analyze instead of rescanning conflicts/diffs
/// every frame.
pub struct MergePlanCache {
    pub labels: std::sync::Arc<[String]>,
    pub adb_auto: usize,
    pub has_duplicate_id: bool,
    /// Indices into `plan.conflicts` of non-.adb conflicts.
    pub other: Vec<usize>,
    pub diffs: Vec<MergeDiffCache>,
    /// Unresolved count keyed by choices generation.
    pub unresolved: Option<(u64, usize)>,
    /// Cumulative hunk offsets keyed by width bits.
    pub hunk_offsets: Option<(u32, u64, std::sync::Arc<Vec<f32>>)>,
}

/// Which merge the current plan/selection is: several
/// mods, or one mod's paks consolidated (pak merge).
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum MergePlanKind {
    #[default]
    Mods,
    Pak,
}

/// Which merge worker job is running (Analyze, Build, or
/// the pre-export Check): all three report progress and
/// take a cancel through the core progress sink.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MergeJobKind {
    Analyze,
    Build,
    Check,
    /// Export phase after a merge build (or a plain
    /// Mods-page export): progress + cancel checkpoints
    /// inside the export sequence.
    Export,
    /// Legacy Merge Paks analyze.
    PakAnalyze,
    /// Legacy Merge Paks merge/write.
    PakMerge,
}

impl MergeJobKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Analyze => "Analyzing",
            Self::Build => "Building merged mod",
            Self::Check => "Checking merged result",
            Self::Export => "Exporting",
            Self::PakAnalyze => "Analyzing paks",
            Self::PakMerge => "Merging paks",
        }
    }
}

/// Live progress of the running merge job, written by the
/// worker's sink and read by the page each frame. `total`
/// 0 = a phase with no countable units (label only).
pub struct MergeJobProgress {
    pub label: &'static str,
    pub done: usize,
    pub total: usize,
    /// False once the job passes the point cancel can
    /// honour (the check's scratch export): the button
    /// disables instead of promising a stop it cannot do.
    pub cancellable: bool,
}

/// The running merge job: cancel flag + progress cell the
/// worker writes, plus whether the user already asked to
/// cancel (a result that raced past the last checkpoint
/// is still discarded on landing).
pub struct MergeJobState {
    pub kind: MergeJobKind,
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub progress: std::sync::Arc<std::sync::Mutex<MergeJobProgress>>,
    pub cancelling: bool,
}

impl MergeJobState {
    pub fn new(kind: MergeJobKind, total: usize) -> Self {
        Self {
            kind,
            cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            progress: std::sync::Arc::new(std::sync::Mutex::new(MergeJobProgress {
                label: "Loading sources",
                done: 0,
                total,
                cancellable: true,
            })),
            cancelling: false,
        }
    }

    /// Core progress sink for the worker: records the
    /// phase/counts for the page and answers the cancel
    /// flag at every checkpoint.
    /// Labelled sink for export / legacy pak jobs, whose
    /// phases are plain labels (same progress cell).
    pub fn labelled_sink(
        &self,
    ) -> std::sync::Arc<dyn Fn(&'static str, usize, usize) -> bool + Send + Sync> {
        let cancel = std::sync::Arc::clone(&self.cancel);
        let progress = std::sync::Arc::clone(&self.progress);
        std::sync::Arc::new(move |label, done, total| {
            if let Ok(mut cell) = progress.lock() {
                cell.label = label;
                cell.done = done;
                cell.total = total;
                cell.cancellable = true;
            }
            !cancel.load(std::sync::atomic::Ordering::Relaxed)
        })
    }

    pub fn sink(&self) -> modforge_core::mod_merge::MergeProgressSink {
        let cancel = std::sync::Arc::clone(&self.cancel);
        let progress = std::sync::Arc::clone(&self.progress);
        std::sync::Arc::new(move |update| {
            if let Ok(mut cell) = progress.lock() {
                cell.label = update.phase.label();
                cell.done = update.done;
                cell.total = update.total;
                cell.cancellable = true;
            }
            !cancel.load(std::sync::atomic::Ordering::Relaxed)
        })
    }
}

/// A finished merge build waiting for the busy slot to
/// free before its export starts: the build landing runs
/// while its own job still owns `busy` (JobDone follows
/// the result), and `start_export` refuses while busy.
/// Consumed by the JobDone/failure handler in the same
/// poll drain, so no user action can interleave.
pub enum PendingMergeExport {
    /// Install into the game's Mods/: the merged mod is
    /// already in the loaded list; export it by id.
    Install { id: String },
    /// Export to a chosen output folder (not installed).
    Folder {
        folder_mode: bool,
        id: String,
        dest: PathBuf,
        root: PathBuf,
        ids: Vec<String>,
        choices_rev: u64,
        kind: MergePlanKind,
        game_dir: String,
        config_dir: PathBuf,
        out: Box<modforge_core::mod_merge::MergeOutput>,
    },
}

pub struct MergeState {
    pub sources: Vec<PathBuf>,
    pub plan: Option<modforge_core::pak::MergePlan>,
    pub choices: std::collections::HashMap<String, usize>,
    /// Manual merged-result text per pak entry key (the
    /// pak-conflict editor); ships verbatim, resolves the
    /// conflict without a source pick.
    pub pak_custom: std::collections::HashMap<String, String>,
    /// Editor buffers for pak conflicts, separate from
    /// `pak_custom`: merely opening the editor must not
    /// resolve the conflict with the seed text.
    pub pak_editor_buf: std::collections::HashMap<String, String>,
    /// Pak conflict offsets keyed by width bits, and
    /// unresolved count keyed by pak choices generation;
    /// both cleared wherever the pak plan resets.
    pub pak_offsets: Option<(u32, u64, std::sync::Arc<Vec<f32>>)>,
    pub pak_choices_gen: u64,
    pub pak_unresolved: Option<(u64, usize)>,
    pub output: String,
    /// Merge-mods section: ids of the loaded mods ticked for
    /// merging, in explicit merge order (tick order, then
    /// ↑/↓ / A–Z). The order is load-bearing — *whatever*
    /// and conflict defaults resolve last-wins — so it is
    /// shown numbered and never derived from a hash set.
    pub mod_sel: Vec<String>,
    pub mod_plan: Option<modforge_core::mod_merge::ModMergePlan>,
    /// Selection (in plan order) the current plan was made for.
    pub mod_plan_ids: Vec<String>,
    /// Mod merge vs pak merge (single selected mod).
    pub mod_plan_kind: MergePlanKind,
    /// Pak-merge source list for the single selected mod,
    /// cached by mod id (pak central directories are not
    /// re-read every frame).
    pub pak_summary: Option<(String, Vec<modforge_core::mod_merge::PakSourceSummary>)>,
    pub mod_choices: std::collections::HashMap<
        modforge_core::mod_merge::ConflictKey,
        modforge_core::mod_merge::Choice,
    >,
    /// Text buffers for the "custom value" fields.
    pub mod_custom: std::collections::HashMap<modforge_core::mod_merge::ConflictKey, String>,
    /// Apply-all loose-file collision strategy (manual default).
    pub loose_strategy: modforge_core::mod_merge::LooseStrategy,
    /// Localization fallback fill for this merge (opt-in,
    /// seeded once from the Settings default).
    pub loc_fallback: bool,
    /// Fallback chain text (`es, fr, de, en`), parsed at
    /// Analyze/Build; English appended when missing.
    pub loc_fallback_chain: String,
    /// Loose-overrides-last pak naming for this merge
    /// (opt-in, seeded once from Settings).
    pub loose_overrides_last: bool,
    /// Settings defaults already seeded into the two
    /// fields above (once per session, so a per-merge
    /// toggle is never overwritten by re-rendering).
    pub merge_options_seeded: bool,
    pub mod_name: String,
    pub mod_id: String,
    /// Merge manifest fields; empty = the old defaults
    /// (config user name / "1.0" / auto source listing).
    pub mod_author: String,
    pub mod_version: String,
    pub mod_description: String,
    /// Chosen merge output root; empty = install into the
    /// game's `Mods/` and export there (the old flow).
    /// Non-empty: the merged mod exports to
    /// `<root>/<modid>/` and is not installed or added to
    /// the loaded mods.
    pub mod_output_root: String,
    /// Bumped on *every* pick mutation, custom-value
    /// keystrokes included (`choices_gen` deliberately
    /// skips those): the pre-export validation result is
    /// keyed by it, so a stale report can never present
    /// itself as checking the current picks.
    pub choices_rev: u64,
    /// Last pre-export check of the merged result, with
    /// the exact state it checked (see [`MergeValidation`]).
    pub validation: Option<MergeValidation>,
    /// Loose files the next export of this mod must copy first.
    pub pending_copies: Option<PendingMergeCopies>,
    /// Side-by-side .adb diff: also list auto-merged entries
    /// (default: conflicts only, auto count is in the header).
    pub adb_show_auto: bool,
    /// Bumped when the *set* of picked conflict keys changes
    /// (not on value-only edits like custom-value typing),
    /// keying the unresolved/shown caches.
    pub choices_gen: u64,
    pub plan_cache: Option<MergePlanCache>,
    /// Conflict-checker overlap counts keyed by (report
    /// generation, selection, titles hash): the per-frame
    /// version rebuilt labels and `ends_with`-scanned every
    /// report group against every label.
    pub overlap_cache: Option<(u64, Vec<String>, u64, usize, usize)>,
    /// Collapsed merge entries (conflict hunks, detailed
    /// diff files, pak conflicts), keyed by entry identity.
    pub collapsed: std::collections::HashSet<String>,
    /// Open manual merged-result editors, same keying.
    /// Collapsed by default: one button, no extra space.
    pub editor_open: std::collections::HashSet<String>,
    /// Bumped on collapse/editor toggles; keys the
    /// virtualization offset caches.
    pub ui_gen: u64,
    /// Folder-source merge: sources are unzipped mod
    /// folders under `folder_root`, scanned explicitly,
    /// instead of the installed mods. The two selections
    /// are kept apart; switching mode resets the plan
    /// (the same modid can exist in both pools).
    pub folder_mode: bool,
    pub folder_root: String,
    /// Exclude-mask text (comma separated wildcards,
    /// e.g. `_*`); applied on Scan, never live.
    pub folder_masks: String,
    /// Last folder scan: candidates + skipped with
    /// reasons. `None` until the first explicit Scan.
    pub folder_scan: Option<modforge_core::mod_merge::FolderSourceScan>,
    /// Ticked folder-source modids in merge order;
    /// a fresh scan ticks every candidate
    /// (select-all-except: untick the exceptions).
    pub folder_sel: Vec<String>,
    /// Running Analyze/Build/Check worker, if any: its
    /// progress row + Cancel button render from this.
    pub job: Option<MergeJobState>,
    /// Finished build whose export starts when the build
    /// job's JobDone frees the busy slot (see
    /// [`PendingMergeExport`]).
    pub pending_export: Option<PendingMergeExport>,
}

impl Default for MergeState {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            plan: None,
            choices: std::collections::HashMap::new(),
            pak_custom: std::collections::HashMap::new(),
            pak_editor_buf: std::collections::HashMap::new(),
            pak_offsets: None,
            pak_choices_gen: 0,
            pak_unresolved: None,
            output: String::new(),
            mod_sel: Vec::new(),
            mod_plan: None,
            mod_plan_ids: Vec::new(),
            mod_plan_kind: MergePlanKind::default(),
            pak_summary: None,
            mod_choices: std::collections::HashMap::new(),
            mod_custom: std::collections::HashMap::new(),
            loose_strategy: modforge_core::mod_merge::LooseStrategy::default(),
            loc_fallback: false,
            loc_fallback_chain: "es, fr, de, en".into(),
            loose_overrides_last: false,
            merge_options_seeded: false,
            mod_name: String::new(),
            mod_id: String::new(),
            mod_author: String::new(),
            mod_version: String::new(),
            mod_description: String::new(),
            mod_output_root: String::new(),
            choices_rev: 0,
            validation: None,
            pending_copies: None,
            adb_show_auto: false,
            choices_gen: 0,
            plan_cache: None,
            overlap_cache: None,
            collapsed: std::collections::HashSet::new(),
            editor_open: std::collections::HashSet::new(),
            ui_gen: 0,
            folder_mode: false,
            folder_root: String::new(),
            // Backup/hidden folders excluded by default;
            // they still list as skipped with the mask
            // named, and clearing the field + rescanning
            // brings them back.
            folder_masks: "_*, .*".into(),
            folder_scan: None,
            folder_sel: Vec::new(),
            job: None,
            pending_export: None,
        }
    }
}

/// A pre-export check of the merged result (scratch
/// export + folder checker, nothing installed), keyed by
/// the state it checked: selection in merge order, pick
/// revision, output id and merge kind. Any of those
/// moving makes the report stale — shown as stale, never
/// as findings for the current merge.
pub struct MergeValidation {
    pub ids: Vec<String>,
    pub choices_rev: u64,
    pub mod_id: String,
    pub kind: MergePlanKind,
    pub report: modforge_core::validate::ValidationReport,
}

impl MergeValidation {
    pub fn is_current(
        &self,
        ids: &[String],
        choices_rev: u64,
        mod_id: &str,
        kind: MergePlanKind,
    ) -> bool {
        self.ids == ids
            && self.choices_rev == choices_rev
            && self.mod_id == mod_id
            && self.kind == kind
    }
}

/// Merged loose files waiting for the merged mod's first export.
pub struct PendingMergeCopies {
    pub mod_id: String,
    pub copies: Vec<modforge_core::mod_merge::LooseCopy>,
    pub provenance: String,
    /// Pak merge: export as exactly one Data/<modid>.pak.
    pub single_data_pak: bool,
    /// Loose-overrides-last naming the merge was built
    /// with; its export packs loose files into the zzz
    /// pak (never with single_data_pak).
    pub loose_overrides_last: bool,
}

/// Scripts page tab (was `show_entities: bool`).
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum ScriptsTab {
    #[default]
    Scripts,
    Entities,
}

/// What to do once an async scripts collect lands (entity
/// save/create flows used to reselect/open synchronously after
/// a main-thread reload).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptsAfterLoad {
    ReselectEntity(String),
    ReselectEntityAndOpenScript {
        entity: Option<String>,
        script: String,
    },
}

#[derive(Default)]
pub struct ScriptsState {
    /// Source scripts loaded from; pointed/search/selection/
    /// tab live in `browser.kinds[Scripts]` (loaded is
    /// derived: loaded_source == pointed).
    pub loaded_source: Option<PageSource>,
    /// Collect job in flight (source+generation token; see
    /// [`LoadGate`]). `loaded`/`loaded_source` only change when
    /// it lands, so a refused (busy) or panicked job never
    /// strands the page in a loaded-but-empty state.
    pub load_gate: LoadGate<PageSource>,
    /// Entities collect in flight, gated the same way.
    pub entities_gate: LoadGate<PageSource>,
    /// Editor text at collect spawn when it was dirty (discard
    /// already confirmed): the result applies only if the text
    /// is unchanged since, so edits made while loading are
    /// never silently dropped.
    pub loading_discard_text: Option<String>,
    /// Post-load action for entity save/create flows.
    pub pending_after_load: Option<ScriptsAfterLoad>,
    /// Cached id of the source mod (empty for base game),
    /// refreshed when it no longer matches the forge.
    pub mod_id: String,
    /// LoadScript targets missing from the current source, computed
    /// on reload (reading every script per frame is not an option
    /// at base-game scale).
    pub missing_refs: Vec<String>,
    /// `missing_refs` pre-joined for the warning label (joining
    /// per frame allocated a fresh string every frame).
    pub missing_refs_joined: String,
    /// Index of the entry-point script, computed on reload
    /// (scanning 26k scripts per frame for the warning + star
    /// tag was pure waste).
    pub entry_index: Option<usize>,
    /// Filtered script indices for the virtualized list, keyed by
    /// search text; cleared on reload.
    pub filtered_cache: Option<(String, IndexRows)>,
    /// Filtered entity indices, same shape/key as
    /// `filtered_cache`; cleared when entities reload/unload.
    pub entities_filtered_cache: Option<(String, IndexRows)>,
    /// Syntax problems cached by (text hash, text len): the check
    /// ran over the whole editor buffer every frame.
    pub syntax_cache: Option<(u64, usize, Vec<modforge_core::lua::SyntaxProblem>)>,
    /// Highlighted layout job cached by (text hash, text len):
    /// re-highlighting a long script on every layout call made
    /// opening/scrolling it crawl.
    pub highlight_cache: Option<(u64, usize, egui::text::LayoutJob)>,
    /// Lowercased script paths, computed on reload for the
    /// entities tab's known-script checks.
    pub known_scripts: std::collections::HashSet<String>,
    pub scripts: Vec<modforge_core::lua::LuaScript>,
    /// LoadScript refs of the open script, cached by
    /// (selected, text hash) for clickable relation links.
    pub refs_cache: Option<(usize, u64, Vec<String>)>,
    pub text: String,
    /// Text as last opened/saved; `dirty` is derived from it so
    /// undoing back to the saved text clears the unsaved state.
    pub saved_text: String,
    pub dirty: bool,
    /// Autocomplete popup state for the script editor.
    pub completion_selected: usize,
    pub completion_prefix: String,
    /// Editor cursor as a byte offset into `text`, from the last frame.
    pub editor_cursor: Option<usize>,
    pub editor_focused: bool,
    /// Pending syntax-error jump: byte span to select + scroll
    /// to in the editor next frame (error label click).
    pub editor_jump: Option<(usize, usize)>,
    /// (cursor, prefix) the user dismissed with Esc; the popup stays
    /// hidden until either changes.
    pub completion_dismissed: Option<(usize, String)>,
    pub entities: Vec<modforge_core::entities::EntityDef>,
    /// Entities load lazily on first Entities-tab show (collecting
    /// them on every reload taxed the Scripts tab too); reload
    /// clears this.
    pub entities_loaded: bool,
    pub entity_name: String,
    pub entity_script: String,
    pub entity_invisible: bool,
    pub new_entity_name: String,
    pub new_entity_script: String,
}

impl ScriptsState {
    /// Load an entity into the edit form (selection,
    /// reselect, reload-restore and relation jumps all
    /// sync the same three fields).
    pub fn sync_entity_form(&mut self, index: usize) {
        let Some(ent) = self.entities.get(index) else {
            return;
        };
        self.entity_name.clone_from(&ent.name);
        match &ent.script {
            Some(script) => self.entity_script.clone_from(script),
            None => self.entity_script.clear(),
        }
        self.entity_invisible = ent.invisible;
    }
}

/// The settings form is just an editable clone of the config.
pub type SettingsForm = modforge_core::user_config::UserConfig;

/// Archive page mode.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveMode {
    #[default]
    Decompress,
    Compress,
    Repack,
}

#[derive(Default, Clone)]
pub struct ArchiveState {
    pub mode: ArchiveMode,
    pub input: String,
    pub output: String,
    pub done_output: Option<PathBuf>,
    /// Re-pack plan resolved when the input was picked
    /// (output preview + whether the choice popup is
    /// needed); recomputed on Go so a stale plan cannot
    /// overwrite something that appeared since.
    pub repack_plan: Option<modforge_core::archive::RepackPlan>,
    /// The output-exists choice popup is open.
    pub repack_choice_open: bool,
}

/// Pre-rendered item-detail rows, computed once per selection.
/// Rebuilding these every frame (serializing every attribute,
/// counting XML descendants, labelling every related item) made
/// scrolling the items list crawl whenever an item was selected.
pub struct ItemDetailCache {
    pub key: crate::app::BundleKey,
    /// (bundle index, class, label, id), excluding the item itself.
    pub related: Vec<(usize, &'static str, String, String)>,
    /// (attribute index, name, shown value, has Copy-XML button,
    /// clickable relation target when the value references one).
    pub attrs: Vec<(usize, &'static str, String, bool, Option<AttrLink>)>,
    pub storm_xml: Option<String>,
    /// Per-frame detail header/actions, computed once per
    /// selection instead of every frame (label clone, console
    /// command formatting, lang-key/icon attribute scans).
    pub label: String,
    pub console_command: Option<String>,
    pub has_lang_keys: bool,
    pub has_icon: bool,
}

/// Where a clickable item-attribute value leads in the
/// Browser. `Unresolved` is a known reference shape whose
/// target is not in the loaded pool: shown muted with a
/// reason, never a dead click.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttrLink {
    Item(String),
    Localization(String),
    Texture(String),
    File(String),
    Audio(String),
    Script(String),
    Material(String),
    Adb(String),
    Unresolved,
}

/// Cached relation index over the current item pool (source rows
/// first, then base game). Pool entries are (source, row index);
/// the index itself is built once per generation in parallel.
pub struct RelationCache {
    pub generation: u64,
    pub source: Option<usize>,
    pub pool: Vec<(Option<usize>, usize)>,
    pub index: modforge_core::relations::RelationIndex,
}

/// One item row referencing a texture: pool source
/// (`None` = base game), row index in that pool, and the
/// referencing attribute (`IconId`, …).
#[derive(Debug, Clone, Copy)]
pub struct ItemTextureRef {
    pub source: Option<usize>,
    pub index: usize,
    pub attr: &'static str,
}

/// One material referencing a texture: entry index in the
/// loaded Materials list, sub-material name (`None` =
/// root), and texture map (`Diffuse`, …).
#[derive(Debug, Clone)]
pub struct MaterialTextureRef {
    pub entry: usize,
    pub material: Option<String>,
    pub map: Option<String>,
}

/// What a texture back-link index was built from. Any
/// change rebuilds: item data generation, the Textures
/// pointed source (which item pools are in scope), and the
/// Materials pane generation + loaded source (which
/// materials are in scope). Only already-loaded kinds are
/// searched — building never loads anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureRefsKey {
    pub items_generation: u64,
    pub textures_source: PageSource,
    pub materials_generation: u64,
    pub materials_source: Option<PageSource>,
}

/// Cached reverse texture-reference indexes (Textures
/// detail "Used by"), built once per [`TextureRefsKey`]
/// (parallel extraction over the loaded pools). Scope
/// labels name exactly what was
/// searched, so an empty result never claims more than
/// the loaded kinds cover: `None` = that kind was not
/// loaded and was not searched at all.
pub struct TextureRefsCache {
    pub key: TextureRefsKey,
    pub items: modforge_core::texture_refs::TextureRefIndex<ItemTextureRef>,
    pub materials: modforge_core::texture_refs::TextureRefIndex<MaterialTextureRef>,
    /// Searched item pools, e.g. "mod x + base game".
    pub items_scope: Option<String>,
    /// Item pools in scope but not loaded, e.g. "base
    /// game items not loaded" (empty when all searched).
    pub items_missing: String,
    /// Searched materials source label.
    pub materials_scope: Option<String>,
}

/// Which layer of the related-items graph a copy operates on
/// (was a bare `direct: bool`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BundleScope {
    Direct,
    Whole,
}

/// Whether a cvar key is in the open cfg file, and how
/// (was `Option<(bool, bool)>` = (present, commented); both can
/// be true at once, so this is a struct, not an enum).
#[derive(Clone, Copy)]
pub struct ConfigPresence {
    pub present: bool,
    pub commented: bool,
}

/// One duplicate-merge decision in the cfg editor: which occurrence
/// survives, where it ends up, and what happens to the others.
#[derive(Clone)]
pub struct ConfigDuplicateDecision {
    pub keep_index: usize,
    pub use_last_position: bool,
    pub comment_others: bool,
    /// Hand-merged surviving line pieces: key spelling, value and
    /// inline comment can each come from a different (even deleted)
    /// occurrence, or be typed manually.
    pub key: String,
    pub value: String,
    pub comment: String,
    /// True once the user explicitly chose (same-value groups are
    /// obvious and count as resolved without a click).
    pub explicit: bool,
}

/// One cvar-catalog row, pre-rendered for the catalog list.
pub struct ConfigCatalogEntry {
    pub key: std::borrow::Cow<'static, str>,
    pub category: std::borrow::Cow<'static, str>,
    pub description: std::borrow::Cow<'static, str>,
    pub kind: &'static str,
    pub is_command: bool,
}

/// Per-frame caches for the config page. The page used to clone
/// the whole document, re-run analysis+summary (twice), rebuild
/// the filtered line list, the duplicate groups and the entire
/// 487-entry catalog with cloned strings on every frame. All of
/// it is keyed by a hash of the document (plus the relevant
/// search/filter text), so an unchanged file costs one hash pass
/// over its strings and no allocations.
#[derive(Default)]
pub struct ConfigCache {
    hash: Option<u64>,
    pub analysis: Vec<cfg::CfgLineAnalysis>,
    pub summary: cfg::CfgSummary,
    pub active_counts: std::collections::BTreeMap<String, usize>,
    pub commented: std::collections::BTreeSet<String>,
    groups: Option<Vec<cfg::CfgDuplicateGroup>>,
    filtered_key: Option<(String, bool, bool)>,
    filtered: Vec<usize>,
    catalog_key: Option<(String, Option<&'static str>, u64)>,
    categories_key: u64,
    /// Hash of the imported cvar dump; reset on import/clear.
    dump_hash: Option<u64>,
    categories: Vec<&'static str>,
    entries: Vec<ConfigCatalogEntry>,
}

impl App {
    /// Height for a page's main list: the viewport minus the chrome
    /// above it, with a floor for small windows. Replaces fixed caps
    /// (560px etc.) that made tall windows scroll for no reason.
    pub fn page_list_height(&self, reserved: f32) -> f32 {
        (self.page_height - reserved).max(340.0)
    }

    /// List/detail height inside the Browser scaffold: same
    /// reserved chrome for every kind (see
    /// `widgets::KIND_LIST_RESERVED`), so no kind's list top
    /// or bottom sits higher than its neighbours'.
    pub fn browser_list_height(&self) -> f32 {
        self.page_list_height(widgets::KIND_LIST_RESERVED)
    }

    pub fn page_ui(&mut self, ui: &mut egui::Ui) {
        match self.page {
            Page::Home => self.home_page(ui),
            Page::Mods => self.mods_page(ui),
            Page::ModEdit => self.mod_edit_page(ui),
            Page::ItemEdit => self.item_edit_page(ui),
            Page::Storm => self.storm_page(ui),
            Page::LangEdit => self.lang_edit_page(ui),
            Page::SingleRaw => self.single_raw_page(ui),
            Page::Archive => self.archive_page(ui),
            Page::KcdConverter => self.kcd_page(ui),
            Page::Loadouts => self.loadouts_page(ui),
            Page::Conflicts => self.conflicts_page(ui),
            Page::Skin => self.skin_page(ui),
            Page::Merge => self.merge_page(ui),
            Page::RecipeBuilder => self.recipe_page(ui),
            Page::Config => self.config_page(ui),
            Page::Settings => self.settings_page(ui),
            Page::Browser => self.browser_page(ui),
        }
    }

    pub(super) fn home_page(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(60.0);
            ui.label(
                egui::RichText::new("ModForge")
                    .size(36.0)
                    .strong()
                    .color(ACCENT),
            );
            muted_label(ui, self.t("ui_app_subtitle"));
            ui.add_space(24.0);
            let btn = egui::vec2(320.0, 38.0);
            if primary_button_sized(ui, &self.t("ui_open_mods"), btn).clicked() {
                self.navigate(Page::Mods);
            }
            if primary_button_sized(ui, &self.t("ui_open_items"), btn).clicked() {
                self.navigate_browser(BrowserKind::Items);
            }
            if sized_button(ui, btn, self.t("ui_settings")) {
                self.open_settings();
            }
            // recently opened mods (roadmap): indices only, names
            // borrowed at render time instead of cloned per frame
            let mut open = None;
            let mut shown_recent = false;
            for id in &self.recent.ids {
                let Some(i) = self
                    .forge
                    .as_ref()
                    .and_then(|f| f.mods.iter().position(|m| &m.id == id))
                else {
                    continue;
                };
                if !shown_recent {
                    ui.add_space(16.0);
                    muted_label(ui, self.t("ui_recent_mods"));
                    shown_recent = true;
                }
                let m = &self.forge().mods[i];
                let name = m.title();
                if sized_button(ui, btn, name) {
                    open = Some(i);
                }
            }
            if shown_recent && let Some(i) = open {
                self.open_mod_edit(i);
                return;
            }
            ui.add_space(12.0);
            // Disabled while KCD2 is already running
            // (detection cached, rechecked every 2s).
            let game_running = self.game_running_cached(ui.ctx());
            let launch = ui.add_enabled_ui(!game_running, |ui| {
                sized_button(
                    ui,
                    btn,
                    if game_running {
                        "▶ Game running"
                    } else {
                        "▶ Launch game (Steam)"
                    },
                )
            });
            if launch.inner {
                let config_dir = self.forge().config_dir.clone();
                let launch = crate::app::launch_game_steam(&config_dir);
                // Only promise the log when output really
                // lands there: with Steam already running
                // (Linux) the game inherits that Steam's
                // original stdout/stderr instead.
                if launch.output_to_log {
                    self.info(format!(
                        "Launching KCD2 via Steam — output goes to {}",
                        launch.log_path.display()
                    ));
                } else {
                    self.info("Launching KCD2 via Steam".to_owned());
                }
            }
            if sized_button(ui, btn, self.t("ui_open_game_dir")) {
                if self.forge().user_config.game_dir.trim().is_empty() {
                    self.warn_key("ui_loadout_no_gamedir", &[]);
                } else {
                    open_in_file_manager(std::path::Path::new(&self.forge().user_config.game_dir));
                }
            }
            ui.add_space(24.0);
            // Under everything, red, same size as the other
            // Home actions. Goes through request_close, so
            // modified data gets the window-close "are you
            // sure" with the exact dirty reasons.
            if danger_button_sized(ui, &self.t("ui_close"), btn).clicked() {
                self.request_close();
            }
        });
    }
}

#[cfg(test)]
mod tests;
