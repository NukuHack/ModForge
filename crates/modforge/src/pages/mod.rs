//! Page UIs: Home, Mods, Mod Edit, Items, Localization, Archive,
//! Image Convert, KCD Converter, Loadouts, Conflicts, Settings.

use crate::app::{
    open_in_file_manager, App, BrowserKind, BrowserView, BundleIds, ConfirmAction, GameRunningGate,
    IncompleteLoadGate, JobMsg, LangTypeFilter, Modal, Page, ACCENT, DANGER, MUTED, SUCCESS,
    SURFACE, TEXT, TITLEBAR, WARNING,
};
use modforge_core::cfg;
use modforge_core::language::Language;
use modforge_core::model::{ItemEntry, ModData, ModItem, LANG_ATTR_HINTS};
use modforge_core::mods::{
    author_name_problem, bump_version, game_dir_problems, generate_mod_id, invalid_mod_ids,
    is_user_mod, mod_id_valid, pak_fingerprint, starting_inventory_read, starting_inventory_write,
    trash_list, trash_move, trash_restore, write_mod_order, LoadoutSlot,
};
use modforge_core::paths::{mod_folder, mods_dir};
use modforge_core::services::{
    check_mod_items, export_as_plan, export_mod_as, export_mod_with_options, icon_rgba_by_id,
    load_mod, manifest_lossy_warnings, write_manifest, ExportOptions,
};
use std::path::PathBuf;

mod adb;
mod archive;
mod audio;
mod browser;
mod config;
mod conflicts;
mod files;
mod items;
mod lang;
mod loadouts;
mod materials;
mod merge;
mod mods;
mod scripts;
mod settings;
mod skin;
mod textures;
mod widgets;

pub use widgets::{
    attr_rows, card, cfg_badge, combo_value, danger_button, ensure_filtered, entity_form, form_row,
    grid_row, header, kind_controls, kind_status_line, kind_warning_line, language_selector,
    list_column, list_column_ui, list_selectable, list_selectable_font, list_width, load_prompt,
    loading_placeholder, loading_prompt, muted_label, muted_small, page_header, path_edit_row,
    path_pick_button, pick_file, pick_folder, primary_button, primary_button_sized, related_row,
    removable_list, search_field, section_label, truncate_ellipsis, undo_redo_buttons, vscroll,
    vscroll_min, warning_line, wide_text, PathPick, CFG_RED,
};
use widgets::{
    cfg_badge_if, cfg_comment_field, cfg_doc_hash, cfg_duplicate_badge, cfg_format_number,
    cfg_line_has_issue, cfg_line_matches, cfg_numeric_step, cfg_text_field, copy_button,
    dropped_files, filled_frame, fnv_hash, radio_pair, related_section, sized_button,
    small_hover_button,
};

#[derive(Default, Clone, PartialEq, Eq)]
pub struct ModForm {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub created_on: String,
    pub description: String,
    pub modifies_level: bool,
    pub supported: Vec<String>,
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
        }
    }
    /// Fieldwise compare without rebuilding a form (the
    /// close guard ran this every frame, cloning 6 strings).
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

    /// Remap the in-flight token's source after a mod rescan,
    /// like `loaded_source`: indices must not point at a
    /// different mod when the result lands.
    pub fn remap(&mut self, map: impl Fn(S) -> S) {
        if let Some(token) = &mut self.loading {
            token.source = map(token.source.clone());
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

#[derive(Default)]
pub struct AudioState {
    pub source: AudioSource,
    /// Source the current entries were loaded from; selector
    /// changes only move `source`, loading is a button click.
    pub loaded_source: Option<AudioSource>,
    pub pending_source: Option<AudioSource>,
    pub load_gate: LoadGate<PageSource>,
    pub entries: Vec<modforge_core::audio::CollectedAudio>,
    /// Filtered row indices, keyed by search text; cleared when
    /// the entry list is replaced.
    pub filter_cache: Option<(String, IndexRows)>,
    pub source_label: String,
    pub selected: Option<usize>,
    pub search: String,
    /// Clone destination mod (None = not chosen yet).
    pub clone_mod: Option<usize>,
    pub pending_write: Option<PendingFileWrite>,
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

/// One loaded kind entry plus editor bookkeeping, shared by
/// Materials and ADB (they were twin structs with twin impls):
/// baseline serialized on the collect worker so selecting
/// never serializes on the click frame, dirty cached and
/// recomputed only on edit/save (serializing per repaint
/// taxed the frame at base-game scale).
pub trait EntryDoc {
    fn serialize_doc(&self) -> String;
    /// Loose file editable in place (`None` = inside a pak).
    fn loose_path(&self) -> Option<&PathBuf>;
    /// Inner path, for the Save-as default file name.
    fn inner_path(&self) -> &str;
    /// Adopt a Save-as destination as the loose file.
    fn set_loose_path(&mut self, path: PathBuf);
    /// Original bytes, for unedited save-as/clone verbatim.
    fn read_raw(&self) -> modforge_core::error::Result<Vec<u8>>;
    /// What a reserializing save drops/moves vs the original
    /// bytes; cleared once such a save lands (the new file
    /// is canonical).
    fn lossy_warnings(&self) -> &[String];
    fn clear_lossy(&mut self);
    /// Novel shapes vs the known-shape registry. Cached by
    /// `EntryState` (detail panes used to re-walk the whole
    /// tree every frame); refreshed on save.
    fn novel_shapes(&self) -> Vec<String>;
    /// Alloc-free search match; runs only on search change
    /// (filtered indices are cached).
    fn matches_search(&self, needle: &str) -> bool;
}

impl EntryDoc for modforge_core::material::CollectedMaterial {
    fn serialize_doc(&self) -> String {
        self.file.serialize()
    }
    fn loose_path(&self) -> Option<&PathBuf> {
        self.loose.as_ref()
    }
    fn inner_path(&self) -> &str {
        &self.inner
    }
    fn set_loose_path(&mut self, path: PathBuf) {
        self.loose = Some(path);
        self.pak = None;
    }
    fn read_raw(&self) -> modforge_core::error::Result<Vec<u8>> {
        modforge_core::material::read_collected_material(self)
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
    fn matches_search(&self, needle: &str) -> bool {
        use modforge_core::util::contains_ignore_case;
        if needle.is_empty()
            || contains_ignore_case(&self.inner, needle)
            || contains_ignore_case(&self.source, needle)
        {
            return true;
        }
        self.file.materials().iter().any(|m| {
            [m.name(), m.shader(), m.surface_type()]
                .into_iter()
                .flatten()
                .any(|v| contains_ignore_case(v, needle))
        }) || self
            .file
            .texture_files()
            .iter()
            .any(|t| contains_ignore_case(t, needle))
    }
}

impl EntryDoc for modforge_core::adb::CollectedAdb {
    fn serialize_doc(&self) -> String {
        self.db.serialize()
    }
    fn loose_path(&self) -> Option<&PathBuf> {
        self.loose.as_ref()
    }
    fn inner_path(&self) -> &str {
        &self.inner
    }
    fn set_loose_path(&mut self, path: PathBuf) {
        self.loose = Some(path);
        self.pak = None;
    }
    fn read_raw(&self) -> modforge_core::error::Result<Vec<u8>> {
        modforge_core::adb::read_collected_adb(self)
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
                .iter()
                .any(|n| contains_ignore_case(n, needle))
    }
}

pub struct EntryState<T: EntryDoc> {
    pub collected: T,
    pub saved_text: Option<String>,
    pub cached_dirty: bool,
    /// Novel shapes at load/last save (see `EntryDoc`).
    pub novel: Vec<String>,
}

pub type MaterialEntryState = EntryState<modforge_core::material::CollectedMaterial>;
pub type AdbEntryState = EntryState<modforge_core::adb::CollectedAdb>;

impl<T: EntryDoc> EntryState<T> {
    pub fn new(collected: T) -> Self {
        let saved_text = Some(collected.serialize_doc());
        let novel = collected.novel_shapes();
        EntryState {
            collected,
            saved_text,
            cached_dirty: false,
            novel,
        }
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
            .is_some_and(|saved| self.collected.serialize_doc() != *saved);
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
        let Some(path) = self.collected.loose_path().cloned() else {
            return EntrySave::PakOnly;
        };
        if !self.cached_dirty {
            return EntrySave::Idle;
        }
        let text = self.collected.serialize_doc();
        match modforge_core::util::write_xml(&text, &path) {
            Ok(()) => {
                self.saved_text = Some(text);
                self.cached_dirty = false;
                let lossy = self.collected.lossy_warnings().to_vec();
                self.collected.clear_lossy();
                self.novel = self.collected.novel_shapes();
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
            match self.collected.read_raw() {
                Ok(bytes) => Some(bytes),
                Err(e) => return EntrySave::Failed(path, e.to_string()),
            }
        };
        let text = self.collected.serialize_doc();
        let written = match &raw {
            Some(bytes) => modforge_core::util::write_atomic(&path, bytes),
            None => modforge_core::util::write_xml(&text, &path),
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
                self.novel = self.collected.novel_shapes();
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

pub type MaterialsSource = PageSource;
pub type FilesSource = PageSource;
pub type AdbSource = PageSource;
pub type AudioSource = PageSource;

#[derive(Default)]
pub struct MaterialsState {
    pub source: MaterialsSource,
    /// Source the current entries were loaded from; selector
    /// changes only move `source`, loading is a button click.
    pub loaded_source: Option<MaterialsSource>,
    /// Selector value waiting on a dirty-discard confirm; applied
    /// when the load actually starts so cancelling keeps the
    /// selector on the loaded source.
    pub pending_source: Option<MaterialsSource>,
    pub load_gate: LoadGate<PageSource>,
    pub entries: Vec<MaterialEntryState>,
    pub selected: Option<usize>,
    /// 0 = root material, 1.. = sub-materials.
    pub material_index: usize,
    pub search: String,
    pub filter_cache: Option<(String, IndexRows)>,
    pub source_label: String,
    pub new_attr_name: String,
    pub new_attr_value: String,
    pub new_param_name: String,
    pub new_param_value: String,
    /// Cached dirty flag (serializing every entry per frame to
    /// derive it would tax the frame at base-game scale).
    pub dirty: bool,
}

impl MaterialsState {
    pub fn refresh_dirty(&mut self) {
        self.dirty = self.entries.iter().any(|e| e.cached_dirty);
    }
    /// Fingerprint of the dirty state a load would discard
    /// (dirty entries + the shared Generic detail), captured
    /// when the user confirms the discard: the landing load
    /// applies only if this still matches, so edits made
    /// while loading are kept. `None` = nothing dirty.
    pub fn dirty_fingerprint(&self, files: &FilesState) -> Option<String> {
        let mut parts: Vec<String> = self
            .entries
            .iter()
            .filter(|e| e.cached_dirty)
            .map(|e| format!("material:\0{}", e.collected.serialize_doc()))
            .collect();
        if let Some(detail) = files.dirty_fingerprint() {
            parts.push(detail);
        }
        (!parts.is_empty()).then(|| parts.join("\0"))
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

    pub fn write_all(&self, overwrite: bool) -> modforge_core::error::Result<()> {
        // Preflighted set write: a blocked member fails before
        // the first file lands (no half-cloned split-DDS set).
        modforge_core::files::write_preserving_set(&self.base, &self.files, overwrite)?;
        Ok(())
    }

    /// Confirmed-overwrite run: Ok = success toast text,
    /// Err = error toast text. One runner for the four kinds'
    /// pending writes (they were identical twins).
    pub fn run(self) -> Result<String, String> {
        match self.write_all(true) {
            Ok(()) => Ok(self.done_message),
            Err(e) => Err(e.to_string()),
        }
    }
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
    const fn name_of(m: &ModData) -> &str {
        if m.name.is_empty() {
            m.id.as_str()
        } else {
            m.name.as_str()
        }
    }
    let current = custom_label.unwrap_or_else(|| {
        value
            .and_then(|i| mods.get(i))
            .map_or(labels.base_game.as_str(), name_of)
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
                if ui.selectable_value(value, Some(i), name_of(m)).clicked() {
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

    /// Finish a confirmed pending write parked on a kind.
    pub fn finish_pending_write(&mut self, pending: &mut Option<PendingFileWrite>) {
        if let Some(pending) = pending.take() {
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

#[derive(Default)]
pub struct FilesState {
    pub source: FilesSource,
    /// Source the current index was loaded from (see
    /// MaterialsState::loaded_source).
    pub loaded_source: Option<FilesSource>,
    pub pending_source: Option<FilesSource>,
    pub load_gate: LoadGate<PageSource>,
    pub entries: Vec<modforge_core::files::IndexedFile>,
    pub selected: Option<usize>,
    pub search: String,
    /// Extension/kind filter text (`xml`, `dds`, `XML`, …).
    pub type_filter: String,
    pub filter_cache: Option<((String, String), IndexRows)>,
    pub source_label: String,
    pub detail: Option<FileDetail>,
    /// Entry `detail` belongs to: the Generic detail of a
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
    /// Clone destination mod (None = not chosen yet).
    pub clone_mod: Option<usize>,
    pub pending_write: Option<PendingFileWrite>,
    /// Add-attribute / add-element drafts keyed by element path.
    pub drafts: std::collections::HashMap<String, (String, String)>,
    /// Hex preview page size in KB (shared across files/clicks;
    /// 0 = not yet initialized to the default).
    pub hex_chunk_kb: usize,
}

impl FilesState {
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
    pub source: AdbSource,
    pub loaded_source: Option<AdbSource>,
    pub pending_source: Option<AdbSource>,
    pub load_gate: LoadGate<PageSource>,
    pub entries: Vec<AdbEntryState>,
    pub selected: Option<usize>,
    pub search: String,
    pub filter_cache: Option<(String, IndexRows)>,
    pub source_label: String,
    pub new_attr_name: String,
    pub new_attr_value: String,
    /// Clone destination mod (None = not chosen yet).
    pub clone_mod: Option<usize>,
    pub pending_write: Option<PendingFileWrite>,
    pub dirty: bool,
}

impl AdbState {
    pub fn refresh_dirty(&mut self) {
        self.dirty = self.entries.iter().any(|e| e.cached_dirty);
    }
    /// See `MaterialsState::dirty_fingerprint`.
    pub fn dirty_fingerprint(&self, files: &FilesState) -> Option<String> {
        let mut parts: Vec<String> = self
            .entries
            .iter()
            .filter(|e| e.cached_dirty)
            .map(|e| format!("adb:\0{}", e.collected.serialize_doc()))
            .collect();
        if let Some(detail) = files.dirty_fingerprint() {
            parts.push(detail);
        }
        (!parts.is_empty()).then(|| parts.join("\0"))
    }
}

#[derive(Default)]
pub struct SkinState {
    pub input: String,
    pub output: String,
    pub groups: [bool; 8],
    pub current: Option<String>,
}

#[derive(Default)]
pub struct MergeState {
    pub sources: Vec<PathBuf>,
    pub plan: Option<modforge_core::pak::MergePlan>,
    /// Identical-duplicate count from the plan, computed once on
    /// Analyze instead of scanning per frame.
    pub identical: usize,
    pub choices: std::collections::HashMap<String, usize>,
    pub output: String,
    /// Merge-mods section: ids of the loaded mods ticked for merging.
    pub mod_sel: std::collections::HashSet<String>,
    pub mod_plan: Option<modforge_core::mod_merge::ModMergePlan>,
    /// Selection (in plan order) the current plan was made for.
    pub mod_plan_ids: Vec<String>,
    pub mod_choices: std::collections::HashMap<
        modforge_core::mod_merge::ConflictKey,
        modforge_core::mod_merge::Choice,
    >,
    /// Text buffers for the "custom value" fields.
    pub mod_custom: std::collections::HashMap<modforge_core::mod_merge::ConflictKey, String>,
    /// Apply-all loose-file collision strategy (manual default).
    pub loose_strategy: modforge_core::mod_merge::LooseStrategy,
    pub mod_name: String,
    pub mod_id: String,
    /// Loose files the next export of this mod must copy first.
    pub pending_copies: Option<PendingMergeCopies>,
    /// Side-by-side .adb diff: also list auto-merged entries
    /// (default: conflicts only, auto count is in the header).
    pub adb_show_auto: bool,
    /// Cached .adb entry row heights per diff (key hashes
    /// titles/summaries/columns), so virtualization offsets
    /// do not re-layout hundreds of token galleys per frame.
    pub adb_heights: std::collections::HashMap<String, Vec<f32>>,
}

/// Merged loose files waiting for the merged mod's first export.
pub struct PendingMergeCopies {
    pub mod_id: String,
    pub copies: Vec<modforge_core::mod_merge::LooseCopy>,
    pub provenance: String,
}

/// Scripts page source: not yet picked (first visit inherits the
/// mod being edited), the base game, or a mod. Was
/// `source_chosen: bool` + `mod_index: Option<usize>`, where
/// (false, Some(_)) was meaningless.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum ScriptsSource {
    #[default]
    Unchosen,
    BaseGame,
    Mod(usize),
}

impl ScriptsSource {
    pub fn remapped(self, remap: impl Fn(Option<usize>) -> Option<usize>) -> Self {
        match self {
            ScriptsSource::Mod(index) => {
                remap(Some(index)).map_or(ScriptsSource::BaseGame, ScriptsSource::Mod)
            }
            other => other,
        }
    }
    pub const fn mod_index(self) -> Option<usize> {
        match self {
            ScriptsSource::Mod(index) => Some(index),
            ScriptsSource::Unchosen | ScriptsSource::BaseGame => None,
        }
    }
    pub const fn from_mod_index(index: Option<usize>) -> Self {
        match index {
            Some(index) => ScriptsSource::Mod(index),
            None => ScriptsSource::BaseGame,
        }
    }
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
pub enum ScriptsAfterLoad {
    ReselectEntity(String),
    ReselectEntityAndOpenScript {
        entity: Option<String>,
        script: String,
    },
}

#[derive(Default)]
pub struct ScriptsState {
    pub source: ScriptsSource,
    /// Scripts for `source` were deliberately loaded (startup
    /// toggle, Settings Load now, or selector change). Opening
    /// the page alone never loads.
    pub loaded: bool,
    /// Source `scripts` were loaded from; switching the
    /// selector back to it reuses them without a reload.
    pub loaded_source: Option<ScriptsSource>,
    /// Collect job in flight (source+generation token; see
    /// [`LoadGate`]). `loaded`/`loaded_source` only change when
    /// it lands, so a refused (busy) or panicked job never
    /// strands the page in a loaded-but-empty state.
    pub load_gate: LoadGate<ScriptsSource>,
    /// Entities collect in flight, gated the same way.
    pub entities_gate: LoadGate<ScriptsSource>,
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
    /// Syntax problems cached by (text hash, text len): the check
    /// ran over the whole editor buffer every frame.
    pub syntax_cache: Option<(u64, usize, Vec<String>)>,
    /// Highlighted layout job cached by (text hash, text len):
    /// re-highlighting a long script on every layout call made
    /// opening/scrolling it crawl.
    pub highlight_cache: Option<(u64, usize, egui::text::LayoutJob)>,
    /// Lowercased script paths, computed on reload for the
    /// entities tab's known-script checks.
    pub known_scripts: std::collections::HashSet<String>,
    pub scripts: Vec<modforge_core::lua::LuaScript>,
    pub selected: Option<usize>,
    /// LoadScript refs of the open script, cached by
    /// (selected, text hash) for clickable relation links.
    pub refs_cache: Option<(usize, u64, Vec<String>)>,
    pub text: String,
    /// Text as last opened/saved; `dirty` is derived from it so
    /// undoing back to the saved text clears the unsaved state.
    pub saved_text: String,
    pub dirty: bool,
    pub search: String,
    /// Autocomplete popup state for the script editor.
    pub completion_selected: usize,
    pub completion_prefix: String,
    /// Editor cursor as a byte offset into `text`, from the last frame.
    pub editor_cursor: Option<usize>,
    pub editor_focused: bool,
    /// (cursor, prefix) the user dismissed with Esc; the popup stays
    /// hidden until either changes.
    pub completion_dismissed: Option<(usize, String)>,
    /// Entities (.ent) tab of the Scripts page.
    pub tab: ScriptsTab,
    pub entities: Vec<modforge_core::entities::EntityDef>,
    /// Entities load lazily on first Entities-tab show (collecting
    /// them on every reload taxed the Scripts tab too); reload
    /// clears this.
    pub entities_loaded: bool,
    pub entity_selected: Option<usize>,
    pub entity_name: String,
    pub entity_script: String,
    pub entity_invisible: bool,
    pub new_entity_name: String,
    pub new_entity_script: String,
}

/// The settings form is just an editable clone of the config;
/// it used to be a field-for-field renamed copy with manual
/// conversion both ways.
pub type SettingsForm = modforge_core::user_config::UserConfig;

/// Archive page mode (was a bare `compress: bool`).
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveMode {
    #[default]
    Decompress,
    Compress,
}

#[derive(Default, Clone)]
pub struct ArchiveState {
    pub mode: ArchiveMode,
    pub input: String,
    pub output: String,
    pub done_output: Option<PathBuf>,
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
    categories: Vec<&'static str>,
    entries: Vec<ConfigCatalogEntry>,
}

impl App {
    /// Kind body heading: inside Browser the scaffold already
    /// showed title + note + kind/toggle row, so the body must
    /// not repeat them (that separation was the complaint);
    /// standalone (tests/legacy) it shows the full scaffold.
    pub(super) fn kind_header(&self, ui: &mut egui::Ui, title: &str, note: &str) {
        if self.page != Page::Browser {
            page_header(ui, title, note);
        }
    }

    /// Height for a page's main list: the viewport minus the chrome
    /// above it, with a floor for small windows. Replaces fixed caps
    /// (560px etc.) that made tall windows scroll for no reason.
    pub fn page_list_height(&self, reserved: f32) -> f32 {
        (self.page_height - reserved).max(340.0)
    }

    pub fn page_ui(&mut self, ui: &mut egui::Ui) {
        // Legacy per-kind pages are Browser kinds now;
        // navigate() redirects them, this covers direct
        // assignment (tests) by converting once.
        let legacy_kind = match self.page {
            Page::Items => Some(BrowserKind::Items),
            Page::Lang => Some(BrowserKind::Localization),
            Page::Audio => Some(BrowserKind::Audio),
            Page::Materials => Some(BrowserKind::Materials),
            Page::Files => Some(BrowserKind::Files),
            Page::Adb => Some(BrowserKind::Adb),
            Page::Scripts => Some(BrowserKind::Scripts),
            _ => None,
        };
        if let Some(kind) = legacy_kind {
            self.page = Page::Browser;
            self.set_browser(kind, BrowserView::Specific);
        }
        match self.page {
            Page::Home => self.home_page(ui),
            Page::Mods => self.mods_page(ui),
            Page::ModEdit => self.mod_edit_page(ui),
            Page::ItemEdit => self.item_edit_page(ui),
            Page::Storm => self.storm_page(ui),
            Page::LangEdit => self.lang_edit_page(ui),
            Page::Archive => self.archive_page(ui),
            Page::KcdConverter => self.kcd_page(ui),
            Page::Loadouts => self.loadouts_page(ui),
            Page::Conflicts => self.conflicts_page(ui),
            Page::Skin => self.skin_page(ui),
            Page::Merge => self.merge_page(ui),
            Page::Config => self.config_page(ui),
            Page::Settings => self.settings_page(ui),
            // Legacy variants were converted to Browser
            // above; listed so the match stays exhaustive
            // without a wildcard hiding new pages.
            Page::Browser
            | Page::Items
            | Page::Lang
            | Page::Audio
            | Page::Materials
            | Page::Files
            | Page::Adb
            | Page::Scripts => self.browser_page(ui),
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
                self.navigate(Page::Items);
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
                let name = if m.name.is_empty() { &m.id } else { &m.name };
                if sized_button(ui, btn, name.as_str()) {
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
                crate::app::open_in_browser(&format!(
                    "steam://rungameid/{}",
                    modforge_core::steam::KCD2_APP_ID
                ));
            }
            if sized_button(ui, btn, self.t("ui_open_game_dir")) {
                if self.forge().user_config.game_dir.trim().is_empty() {
                    self.warn_key("ui_loadout_no_gamedir", &[]);
                } else {
                    open_in_file_manager(std::path::Path::new(&self.forge().user_config.game_dir));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{EntrySave, EntryState, PageSource};
    use std::path::PathBuf;

    #[test]
    fn entry_save_failure_keeps_dirty_and_baseline() {
        // Fault injection: loose path's parent is a file, so
        // the atomic write fails. The entry must stay dirty
        // with its baseline untouched (never marked saved),
        // and the error must surface with the path.
        let dir = std::env::temp_dir().join(format!("modforge-entry-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("blocker"), b"file").unwrap();
        let collected = modforge_core::material::CollectedMaterial {
            inner: "Materials/x.mtl".to_owned(),
            source: String::new(),
            loose: Some(dir.join("blocker/x.mtl")),
            pak: None,
            size: 0,
            file: modforge_core::material::MaterialFile::parse_str(
                "<Material Name=\"x\" Shader=\"Illum\"/>",
            )
            .unwrap(),
            lossy: Vec::new(),
        };
        let mut entry = EntryState::new(collected);
        entry.cached_dirty = true;
        let baseline = entry.saved_text.clone();
        match entry.save_loose() {
            EntrySave::Failed(path, e) => {
                assert!(path.ends_with("blocker/x.mtl"), "{}", path.display());
                assert!(!e.is_empty());
            }
            _ => panic!("expected Failed"),
        }
        assert!(entry.cached_dirty, "failed save stays dirty");
        assert_eq!(entry.saved_text, baseline, "baseline untouched");
        // Save-as onto a folder fails the same way and does
        // not adopt the destination.
        match entry.save_as(dir.clone()) {
            EntrySave::Failed(_, _) => {}
            _ => panic!("expected Failed"),
        }
        assert!(entry.cached_dirty);
        assert_eq!(
            entry.collected.loose.as_deref(),
            Some(dir.join("blocker/x.mtl").as_path()),
            "failed save-as must not adopt the destination"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_source_is_not_base_game() {
        let custom = PageSource::Custom(PathBuf::from("/tmp/some.pak"));
        assert_ne!(custom, PageSource::BaseGame);
        assert_eq!(custom.mod_index(), None);
        assert_eq!(custom.custom_label().as_deref(), Some("/tmp/some.pak"));
        assert_eq!(PageSource::BaseGame.custom_label(), None);
        // A mods rescan must not move a custom source.
        assert_eq!(custom.clone().remapped(|_| None), custom);
        assert_eq!(PageSource::Mod(2).remapped(|_| None), PageSource::BaseGame);
    }
}
