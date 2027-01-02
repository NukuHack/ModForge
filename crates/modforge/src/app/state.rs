//! App state types: pages, browser kinds, selection/load
//! state, toasts, modals and dirty tracking. Pure move out
//! of `app.rs`; re-exported there so call sites are unchanged.

use super::*;

pub const BG: egui::Color32 = egui::Color32::from_rgb(0x1e, 0x1e, 0x2e);
pub const SURFACE: egui::Color32 = egui::Color32::from_rgb(0x18, 0x18, 0x25);
pub const TITLEBAR: egui::Color32 = egui::Color32::from_rgb(0x11, 0x11, 0x1b);
pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x89, 0xb4, 0xfa);
pub const TEXT: egui::Color32 = egui::Color32::from_rgb(0xcd, 0xd6, 0xf4);
/// Secondary text. Was `6c6f85` (3.3:1 on BG — below the
/// WCAG AA 4.5:1 text floor); `a6adc8` measures 7.4:1 on
/// BG, 5.7:1 on the inactive-widget fill. The palette's
/// text pairs are pinned by `shell::contrast_tests`.
pub const MUTED: egui::Color32 = egui::Color32::from_rgb(0xa6, 0xad, 0xc8);
/// Widget fills (inactive / hovered / active-or-focused).
/// Active was plain ACCENT, which put TEXT at 1.5:1 on a
/// keyboard-focused button; `2f3a5f` keeps TEXT at 7.7:1
/// and the ACCENT focus stroke carries the visibility.
pub const INACTIVE_BG: egui::Color32 = egui::Color32::from_rgb(0x31, 0x32, 0x44);
pub const HOVER_BG: egui::Color32 = egui::Color32::from_rgb(0x45, 0x47, 0x5a);
pub const ACTIVE_BG: egui::Color32 = egui::Color32::from_rgb(0x2f, 0x3a, 0x5f);
pub const DANGER: egui::Color32 = egui::Color32::from_rgb(0xf3, 0x8b, 0xa8);
pub const SUCCESS: egui::Color32 = egui::Color32::from_rgb(0xa6, 0xe3, 0xa1);
pub const WARNING: egui::Color32 = egui::Color32::from_rgb(0xf9, 0xe2, 0xaf);

#[derive(Debug, Clone, Copy, PartialEq, Eq, const_enum::VariantName)]
pub enum Page {
    #[name = "ui_home"]
    Home,
    #[name = "ui_mods"]
    Mods,
    #[name = "ui_mod_edit"]
    ModEdit,
    #[name = "ui_item_edit"]
    ItemEdit,
    /// STORM editor page (a real editor, not a Browser kind;
    /// Browser Storm is the browse list that opens it).
    #[name = "ui_storm"]
    Storm,
    #[name = "ui_localization_edit"]
    LangEdit,
    /// Scoped single-row raw editor (one item row / one
    /// localization entry with wrapper context, Form|Text);
    /// the whole-file Raw section stays in the Browser.
    #[name = "ui_single_raw"]
    SingleRaw,
    #[name = "ui_archive_title"]
    Archive,
    #[name = "ui_kcd_title"]
    KcdConverter,
    #[name = "ui_loadouts"]
    Loadouts,
    #[name = "ui_conflicts"]
    Conflicts,
    #[name = "ui_skin"]
    Skin,
    #[name = "ui_merge"]
    Merge,
    /// Blacksmith recipe-builder wizard (guided bundle
    /// generation into a target mod).
    #[name = "ui_recipe_builder"]
    RecipeBuilder,
    #[name = "ui_config"]
    Config,
    #[name = "ui_settings"]
    Settings,
    /// Unified browser over the files/items/storm/
    /// localization/textures/audio/materials/adb/scripts
    /// kinds (see `BrowserKind`). The old per-kind Page
    /// variants were deleted in Browser rework Phase 5:
    /// kinds are reached via `navigate_browser(kind)` /
    /// `goto`, never via a Page redirect.
    #[name = "ui_browser"]
    Browser,
}

/// What the unified Browser page is browsing. Each kind has
/// one list and one detail pane (typed section + collapsible
/// raw file section); there is no view mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, const_enum::VariantName)]
pub enum BrowserKind {
    #[default]
    Files,
    Items,
    Storm,
    Localization,
    Textures,
    Audio,
    Materials,
    Adb,
    Scripts,
}

impl BrowserKind {
    /// This kind's row in the spec table.
    pub const fn spec(self) -> &'static KindSpec {
        &KIND_SPECS[self as usize]
    }

    pub const fn title_key(self) -> &'static str {
        self.spec().title_key
    }

    pub const fn is_item_kind(self) -> bool {
        matches!(self, BrowserKind::Items | BrowserKind::Storm)
    }

    /// Ctrl+F target: the search field of this kind's list.
    pub const fn search_id(self) -> &'static str {
        self.spec().search_id
    }
}

/// Where a load sits in the queue, for button labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadQueueState {
    Idle,
    /// 1-based position among waiting loads.
    Queued(usize),
    Running,
}

/// What an enqueue click did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnqueueOutcome {
    Queued,
    /// Already queued: the click cancelled it.
    Cancelled,
    /// Already running: deduped, no second load.
    AlreadyRunning,
}

/// FIFO load queue: at most one running, each load queued
/// at most once (dedupe is by the load's identity, kind +
/// source). Pure state; `App` starts the actual jobs.
#[derive(Debug)]
pub struct LoadQueue<T> {
    running: Option<T>,
    queued: std::collections::VecDeque<T>,
}

impl<T> Default for LoadQueue<T> {
    fn default() -> Self {
        Self {
            running: None,
            queued: std::collections::VecDeque::new(),
        }
    }
}

impl<T: PartialEq> LoadQueue<T> {
    pub fn state(&self, load: &T) -> LoadQueueState {
        if self.running.as_ref() == Some(load) {
            LoadQueueState::Running
        } else if let Some(pos) = self.queued.iter().position(|q| q == load) {
            LoadQueueState::Queued(pos + 1)
        } else {
            LoadQueueState::Idle
        }
    }

    /// State of the first queued/running load matching
    /// `pred` (Settings shows a kind queued from any
    /// source, not only the selector's current one).
    pub fn state_matching(&self, pred: impl Fn(&T) -> bool) -> LoadQueueState {
        if self.running.as_ref().is_some_and(&pred) {
            LoadQueueState::Running
        } else if let Some(pos) = self.queued.iter().position(&pred) {
            LoadQueueState::Queued(pos + 1)
        } else {
            LoadQueueState::Idle
        }
    }

    /// Queue `load`, or cancel it if already queued
    /// (clicking Queued… again). Running loads dedupe.
    pub fn enqueue(&mut self, load: T) -> EnqueueOutcome {
        match self.state(&load) {
            LoadQueueState::Running => EnqueueOutcome::AlreadyRunning,
            LoadQueueState::Queued(_) => {
                self.queued.retain(|q| q != &load);
                EnqueueOutcome::Cancelled
            }
            LoadQueueState::Idle => {
                self.queued.push_back(load);
                EnqueueOutcome::Queued
            }
        }
    }

    /// Drop queued loads matching `pred` without starting
    /// them (Unload clicked while its reload waited).
    /// Running loads are untouched: unload's gate
    /// invalidation drops their landing, as before.
    pub fn cancel_queued_matching(&mut self, pred: impl Fn(&T) -> bool) {
        self.queued.retain(|q| !pred(q));
    }

    pub fn running_is(&self, pred: impl Fn(&T) -> bool) -> bool {
        self.running.as_ref().is_some_and(pred)
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.running.is_none() && self.queued.is_empty()
    }
}

impl<T: Clone + PartialEq> LoadQueue<T> {
    /// Take the next load to start, marking it running.
    pub fn take_next(&mut self) -> Option<T> {
        if self.running.is_some() {
            return None;
        }
        let load = self.queued.pop_front()?;
        self.running = Some(load.clone());
        Some(load)
    }

    /// The running load's job finished (or failed to
    /// start): clear it so the next can start. A failed
    /// start never drops the rest of the queue.
    pub fn finish_running(&mut self) {
        self.running = None;
    }
}

/// Which file index/detail slot a Files-body render or
/// action targets: the shared Files index (Files kind and
/// every kind's raw section) or the Textures kind's own
/// independent index. Threaded explicitly everywhere the
/// old code swapped the Textures state into `files`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilesTarget {
    Shared,
    Textures,
}

impl FilesTarget {
    pub const fn is_textures(self) -> bool {
        matches!(self, FilesTarget::Textures)
    }
}

/// Stable identity of a selected row, per kind — never a
/// bare index. The index into the current entry list is a
/// derived cache (`ListState::selected_index`), re-resolved
/// by identity after reload/re-filter; a row that is gone
/// clears the selection instead of silently selecting
/// whatever now sits at the old index. Duplicate rows with
/// identical identity (same inner path + origin) remain
/// indistinguishable — the cached index keeps the instance
/// while it still matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectionId {
    /// File-backed row: inner path + origin (pak name /
    /// "loose"), so the same inner path in two paks differs.
    File { inner: String, origin: String },
    /// Table/STORM row: class + id + containing path.
    Item {
        class: String,
        id: String,
        path: String,
    },
    /// Localization key.
    Lang { key: String },
    /// Lua script inner path.
    Script { inner: String },
    /// .ent entity inner path.
    Entity { inner: String },
}

impl SelectionId {
    pub fn file(inner: &str, origin: &str) -> Self {
        SelectionId::File {
            inner: inner.to_owned(),
            origin: origin.to_owned(),
        }
    }
    pub fn matches_file(&self, inner: &str, origin: &str) -> bool {
        matches!(self, SelectionId::File { inner: i, origin: o } if i == inner && o == origin)
    }
}

/// Whether a `goto` may start loading its target kind.
/// Relations never load (the target's Load button is the
/// deliberate next click); deliberate jumps (Open in …
/// editor, Show in Files) load just that kind on the click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadPolicy {
    Never,
    OnClick,
}

/// Identity a navigation funnel jump (`App::goto`) aims at.
/// Exact identities come from selections/history/editor
/// jumps; loose ones (id only, inner-path suffix/contains)
/// come from clickable relations, which know a name, not a
/// row. Matching is per kind in one place
/// (`try_select_goto`), never per caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GotoIdentity {
    /// Item id only: origin mod pool first, then base game.
    ItemId(String),
    /// Exact table/STORM row (class + id, path when known).
    ItemRow {
        class: String,
        id: String,
        path: Option<String>,
    },
    /// Localization key.
    LangKey(String),
    /// Exact inner path (editor jump / Show in Files /
    /// script or entity selection).
    InnerExact(String),
    /// Inner path ending with this (file relation).
    InnerSuffix(String),
    /// Inner path containing this (icon/audio/material/adb/
    /// script name relation).
    InnerContains(String),
    /// File-backed row with origin (history restore: the
    /// same inner path in two paks stays distinct).
    FileRow { inner: String, origin: String },
    /// A containing file for a row kind (table/STORM/
    /// localization XML): landing on the kind list with the
    /// search preset is the target; no row is invented from
    /// a file position.
    ContainingFile(String),
}

impl GotoIdentity {
    /// Human label for the not-found report.
    pub fn label(&self) -> &str {
        match self {
            GotoIdentity::ItemId(id) | GotoIdentity::ItemRow { id, .. } => id,
            GotoIdentity::LangKey(key) => key,
            GotoIdentity::InnerExact(inner)
            | GotoIdentity::InnerSuffix(inner)
            | GotoIdentity::InnerContains(inner)
            | GotoIdentity::ContainingFile(inner)
            | GotoIdentity::FileRow { inner, .. } => inner,
        }
    }
}

/// A `goto` selection waiting for its kind to load for its
/// source. Applied by the Browser page once the data lands;
/// loaded-but-absent is reported, never silently cleared,
/// and a namesake from another source is never selected
/// (pointed source must equal this source first).
#[derive(Debug, Clone)]
pub struct PendingSelection {
    pub kind: BrowserKind,
    pub identity: GotoIdentity,
    pub source: PageSource,
}

/// One list's UI state, same shape for every kind: where
/// the selector points (changing it loads nothing), search
/// and type filter text, and the selection by identity.
#[derive(Default, Clone)]
pub struct ListState {
    /// Selector value; loading it is a deliberate click.
    pub pointed: PageSource,
    /// Selector value parked behind a dirty-discard
    /// confirm; applied when the load actually starts so
    /// cancelling keeps the selector on the loaded source.
    pub pending_source: Option<PageSource>,
    pub search: String,
    pub type_filter: String,
    pub selection: Option<SelectionId>,
    /// Derived index of `selection` in the current entry
    /// list; validated/re-resolved by identity, never the
    /// stored truth on its own.
    pub selected_index: Option<usize>,
}

impl ListState {
    pub fn set_selection(&mut self, selection: SelectionId, index: usize) {
        self.selection = Some(selection);
        self.selected_index = Some(index);
    }
    pub fn clear_selection(&mut self) {
        self.selection = None;
        self.selected_index = None;
    }
    /// Re-resolve the selection against a replaced entry
    /// list. Returns true when the row still exists (index
    /// updated); a gone row clears the selection. No prior
    /// selection stays no selection — first-load defaults
    /// are the caller's existing behavior.
    pub fn reresolve<T>(
        &mut self,
        entries: &[T],
        matches: impl Fn(&SelectionId, &T) -> bool,
    ) -> bool {
        let Some(selection) = &self.selection else {
            self.selected_index = None;
            return false;
        };
        if let Some(index) = self.selected_index
            && entries
                .get(index)
                .is_some_and(|entry| matches(selection, entry))
        {
            return true;
        }
        if let Some(index) = entries.iter().position(|entry| matches(selection, entry)) {
            self.selected_index = Some(index);
            true
        } else {
            self.clear_selection();
            false
        }
    }
}

/// Kind-only list extras: the bits that genuinely differ
/// per kind, in one enum instead of loose App fields.
pub enum KindExtra {
    None,
    Item {
        type_filter: Option<&'static modforge_core::model::ItemEntry>,
        /// Owned snapshot of the selected row (detail takes
        /// it out for the frame and puts it back).
        selected: Option<ModItem>,
    },
    Lang {
        choice: Language,
        type_filter: LangTypeFilter,
        /// Owned snapshot of the selected row + related.
        selected: Option<LangRow>,
    },
    Scripts {
        tab: crate::pages::ScriptsTab,
        /// Source picked yet (first visit inherits the mod
        /// being edited); `pointed` alone cannot say this.
        source_chosen: bool,
        entity_selection: Option<SelectionId>,
        entity_index: Option<usize>,
    },
}

/// Per-kind Browser state: the kind's one list, raw-section
/// expansion (remembered per kind, collapsed by default),
/// and extras.
/// Stored in an array indexed by kind and rendered in
/// place — switching kinds changes only which state is
/// shown, nothing is saved/restored or swapped.
pub struct KindState {
    pub list: ListState,
    pub raw_expanded: bool,
    /// First-visit presets applied (Textures DDS filter,
    /// Storm type filter); afterwards the user's own text
    /// wins.
    pub visited: bool,
    pub extra: KindExtra,
}

impl KindState {
    fn new(kind: BrowserKind) -> Self {
        KindState {
            list: ListState::default(),
            raw_expanded: false,
            visited: false,
            extra: match kind {
                BrowserKind::Items | BrowserKind::Storm => KindExtra::Item {
                    type_filter: None,
                    selected: None,
                },
                BrowserKind::Localization => KindExtra::Lang {
                    choice: Language::ENGLISH,
                    type_filter: LangTypeFilter::All,
                    selected: None,
                },
                BrowserKind::Scripts => KindExtra::Scripts {
                    tab: crate::pages::ScriptsTab::Scripts,
                    source_chosen: false,
                    entity_selection: None,
                    entity_index: None,
                },
                _ => KindExtra::None,
            },
        }
    }
}

/// All nine kind states, indexed by kind.
pub struct KindStates([KindState; 9]);

impl Default for KindStates {
    fn default() -> Self {
        KindStates(std::array::from_fn(|i| KindState::new(BrowserKind::ALL[i])))
    }
}

impl std::ops::Index<BrowserKind> for KindStates {
    type Output = KindState;
    fn index(&self, kind: BrowserKind) -> &KindState {
        &self.0[kind as usize]
    }
}

impl std::ops::IndexMut<BrowserKind> for KindStates {
    fn index_mut(&mut self, kind: BrowserKind) -> &mut KindState {
        &mut self.0[kind as usize]
    }
}

impl KindStates {
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (BrowserKind, &mut KindState)> {
        BrowserKind::ALL.into_iter().zip(self.0.iter_mut())
    }
}

/// Derived load state for one kind/list, computed in one
/// place from pointed vs loaded vs in-flight source
/// instead of open-coded `loaded_source == Some(source)`
/// checks. There is no stored Failed state today: a failed
/// collect toasts and leaves the previous loaded state, so
/// inventing a variant would be decoration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadState {
    NotLoaded,
    Loading {
        source: PageSource,
    },
    Loaded {
        source: PageSource,
    },
    /// Data for another source is loaded; the selector
    /// points elsewhere and Load would switch.
    PointedElsewhere {
        loaded: PageSource,
        pointed: PageSource,
    },
}

impl LoadState {
    pub fn derive(
        pointed: &PageSource,
        loaded: Option<&PageSource>,
        loading: Option<&PageSource>,
    ) -> LoadState {
        if let Some(source) = loading {
            return LoadState::Loading {
                source: source.clone(),
            };
        }
        match loaded {
            None => LoadState::NotLoaded,
            Some(source) if source == pointed => LoadState::Loaded {
                source: source.clone(),
            },
            Some(source) => LoadState::PointedElsewhere {
                loaded: source.clone(),
                pointed: pointed.clone(),
            },
        }
    }
    /// The pointed source's data is what the list shows.
    pub const fn is_loaded(&self) -> bool {
        matches!(self, LoadState::Loaded { .. })
    }
}

/// One row of the kind spec table: everything that answers
/// "what is this kind" without a match smeared across
/// navigation, state and scaffold code. Dispatch that
/// genuinely differs (load/collect, row render, detail)
/// stays as match arms in one place each. Every kind takes
/// base game or a mod; `custom_source` kinds (file-backed)
/// also open a folder/pak/file directly.
#[derive(Debug)]
pub struct KindSpec {
    pub title_key: &'static str,
    /// One-line scaffold note.
    pub note: &'static str,
    pub custom_source: bool,
    /// Ctrl+F search field id for the kind's list.
    pub search_id: &'static str,
}

pub const KIND_SPECS: [KindSpec; 9] = [
    KindSpec {
        title_key: "ui_files",
        note: "Every file in the paks; preview, edit XML, clone into a mod.",
        custom_source: true,
        search_id: "files_search",
    },
    KindSpec {
        title_key: "ui_items",
        note: "Items, perks, buffs and table rows; references are clickable.",
        custom_source: false,
        search_id: "item_search",
    },
    KindSpec {
        title_key: "ui_storm",
        note: "STORM documents; opening a row reaches the STORM editor.",
        custom_source: false,
        search_id: "item_search",
    },
    KindSpec {
        title_key: "ui_localization",
        note: "Localization keys; related rows jump to their items.",
        custom_source: false,
        search_id: "lang_search",
    },
    KindSpec {
        title_key: "ui_textures",
        note: "DDS textures with split-set preview; clone carries the whole set.",
        custom_source: true,
        search_id: "files_search",
    },
    KindSpec {
        title_key: "ui_audio",
        note: "Browse and play audio; waveform seek, Space pauses.",
        custom_source: true,
        search_id: "audio_search",
    },
    KindSpec {
        title_key: "ui_materials",
        note: "Browse and edit .mtl materials.",
        custom_source: true,
        search_id: "materials_search",
    },
    KindSpec {
        title_key: "ui_adb",
        note: "Browse and edit .adb Mannequin animation databases.",
        custom_source: true,
        search_id: "adb_search",
    },
    KindSpec {
        title_key: "ui_scripts",
        note: "Browse and edit Lua scripts and .ent entities.",
        custom_source: false,
        search_id: "scripts_search",
    },
];

/// Settings unload target (was stringly kind names).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnloadTarget {
    Game,
    Mods,
    Kind(BrowserKind),
}

pub struct BrowserState {
    pub kind: BrowserKind,
    /// Per-kind list state, indexed by kind. No swapping:
    /// switching kinds renders a different entry.
    pub kinds: KindStates,
    /// Last Items/Storm kind shown: relation jumps, editors
    /// and history act on that kind's source/selection even
    /// while another kind is on screen (existing behavior).
    pub last_item_kind: BrowserKind,
    /// Decoded DDS preview for the Textures kind, cached by
    /// file location (failures cached too, so a broken texture
    /// is not re-decoded every frame).
    pub texture_preview: Option<TexturePreview>,
    /// Location a DDS decode is running for (worker thread);
    /// stale results for a deselected texture are dropped.
    pub texture_pending: Option<String>,
    /// Vanilla-vs-mod compare for the selected texture
    /// (one, like the preview cache it mirrors).
    pub texture_compare: Option<TextureCompare>,
    /// Location a compare decode/index is running for.
    pub texture_compare_pending: Option<String>,
    /// Other source's file index, cached for compare
    /// (collecting base-game Data per click would re-walk
    /// every pak; one index, replaced when source changes).
    pub texture_compare_index: Option<(PageSource, std::sync::Arc<Vec<IndexedFile>>)>,
    /// List thumbnails (Textures kind): bounded multi-entry
    /// LRU (128 entries / 4 MiB), smallest-mip decodes for
    /// visible rows only, failures cached as empty entries
    /// so a broken texture is not re-decoded per frame.
    pub texture_thumbs: modforge_core::tex::thumbnail::LruCache<String, TextureThumb>,
    /// Locations with a thumbnail decode running (worker);
    /// capped by the spawner, cleared on landing.
    pub texture_thumb_pending: std::collections::HashSet<String>,
    /// XSD-derived editor form for one Files detail
    /// (explicit load click only, never autoloaded).
    pub xsd_form: Option<XsdFormState>,

    /// Navigation-funnel selection waiting for its kind to
    /// load for its source (relation / editor jump / Show
    /// in Files / history restore). One slot: a new goto
    /// replaces it; Load-all clears it.
    pub pending_selection: Option<PendingSelection>,
    /// Row-kind raw section state: which row's containing
    /// file was resolved (on a worker, only when the raw
    /// section is expanded), its anchor, and the typed
    /// check of the raw document. One slot: expanding
    /// another row's raw section replaces it (dirty raw
    /// edits themselves live in the shared detail slot and
    /// are guarded there, never dropped by this cache).
    pub row_raw: Option<RowRawState>,
    /// Last rendered row range of the current kind list
    /// (list id + range), so an Up/Down step can scroll
    /// the virtualized list only when the new selection
    /// is outside it. One slot: only the visible list
    /// can receive keyboard steps.
    pub list_visible: Option<(&'static str, std::ops::Range<usize>)>,
    /// Scroll offset to apply to that list next render
    /// (keyboard step landed outside the visible range).
    pub list_scroll: Option<(&'static str, f32)>,
}

/// Identity of the row whose raw section is resolved:
/// source included, so a namesake row/key from another
/// source never reuses this resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowRawKey {
    Item {
        kind: BrowserKind,
        source: Option<usize>,
        class: String,
        id: String,
        path: String,
    },
    Lang {
        source: Option<usize>,
        language: Language,
        key: String,
    },
}

impl RowRawKey {
    pub fn item(kind: BrowserKind, source: Option<usize>, item: &ModItem) -> Self {
        RowRawKey::Item {
            kind,
            source,
            class: item.entry.class.to_owned(),
            id: item.id.clone(),
            path: item.path.to_string(),
        }
    }
    pub const fn kind(&self) -> BrowserKind {
        match self {
            RowRawKey::Item { kind, .. } => *kind,
            RowRawKey::Lang { .. } => BrowserKind::Localization,
        }
    }
    pub const fn source(&self) -> Option<usize> {
        match self {
            RowRawKey::Item { source, .. } | RowRawKey::Lang { source, .. } => *source,
        }
    }
}

/// Containing-file resolution for one row raw section.
pub enum RowRawResolution {
    /// Expanded, worker not spawned yet (spawned by the
    /// render that first sees this state).
    Unresolved,
    /// Worker running; placeholder shows meanwhile.
    Pending,
    Found(IndexedFile),
    /// Not on disk / row not in file: shown verbatim,
    /// never a silent read-only fallback.
    Missing(String),
}

pub struct RowRawState {
    pub key: RowRawKey,
    pub anchor: modforge_core::row_anchor::RowAnchor,
    pub resolution: RowRawResolution,
    /// Element path of the anchor in the loaded raw
    /// document (highlight + forced-open ancestors);
    /// recomputed when the raw document is edited.
    pub anchor_path: Option<Vec<usize>>,
    /// Typed check of the raw document (row present /
    /// missing after raw edits); `None` until the raw
    /// document has loaded.
    pub check: Option<modforge_core::row_anchor::RowCheck>,
    /// Scroll the highlighted row into view once per
    /// resolution, not every frame.
    pub scroll_pending: bool,
}

impl RowRawState {
    pub const fn new(key: RowRawKey, anchor: modforge_core::row_anchor::RowAnchor) -> Self {
        RowRawState {
            key,
            anchor,
            resolution: RowRawResolution::Unresolved,
            anchor_path: None,
            check: None,
            scroll_pending: true,
        }
    }
    pub const fn entry(&self) -> Option<&IndexedFile> {
        match &self.resolution {
            RowRawResolution::Found(entry) => Some(entry),
            _ => None,
        }
    }
}

impl BrowserState {
    pub fn current(&self) -> &KindState {
        &self.kinds[self.kind]
    }
}

impl Default for BrowserState {
    fn default() -> Self {
        BrowserState {
            kind: BrowserKind::Files,
            kinds: KindStates::default(),
            last_item_kind: BrowserKind::Items,
            texture_preview: None,
            texture_pending: None,
            texture_compare: None,
            texture_compare_pending: None,
            texture_compare_index: None,
            texture_thumbs: modforge_core::tex::thumbnail::LruCache::new(128, 4 * 1024 * 1024),
            texture_thumb_pending: std::collections::HashSet::new(),
            xsd_form: None,
            pending_selection: None,
            row_raw: None,
            list_visible: None,
            list_scroll: None,
        }
    }
}

/// Loaded schema for the XSD form in Files detail,
/// keyed by the file location it was loaded for.
pub struct XsdFormState {
    pub location: String,
    /// Display path of the discovered schema used.
    pub schema_name: String,
    /// Shared by refcount: the form clones it out every
    /// frame to render beside the detail borrow, and a
    /// deep schema clone per frame was pure churn.
    pub schema: Option<std::sync::Arc<modforge_core::xsd::XsdSchema>>,
    /// Named failure (no schema discovered / unreadable).
    pub error: Option<String>,
    pub pending: bool,
}

/// One list thumbnail: uploaded handle, or `None` for a
/// cached decode failure (placeholder shows, no retry
/// until eviction).
pub struct TextureThumb {
    pub handle: Option<egui::TextureHandle>,
}

/// One decoded texture preview: `handle` is `None` when the
/// decode failed, with the reason in `note`. The bounded
/// cache is this one preview: every mip's pixels are kept
/// (channel/mip switches re-upload from RAM, no re-decode),
/// and selecting another texture replaces it wholesale.
pub struct TexturePreview {
    pub location: String,
    pub handle: Option<egui::TextureHandle>,
    /// Decoded mip levels, largest first (raster: one).
    pub mips: Vec<Rgba>,
    pub note: String,
    pub channel: modforge_core::tex::codec::ChannelView,
    /// Shown mip level, clamped to `mips`.
    pub mip: usize,
    /// Display zoom; `None` = fit the viewport.
    pub zoom: Option<f32>,
    /// Pan offset in viewport pixels from centred.
    pub pan: egui::Vec2,
    /// Channel/mip changed since the handle was uploaded.
    pub view_dirty: bool,
    /// Handle uploaded with NEAREST (zoomed pixel view).
    pub nearest: bool,
}

impl TexturePreview {
    pub const fn failed(location: String, note: String) -> Self {
        TexturePreview {
            location,
            handle: None,
            mips: Vec::new(),
            note,
            channel: modforge_core::tex::codec::ChannelView::Rgba,
            mip: 0,
            zoom: None,
            pan: egui::Vec2::ZERO,
            view_dirty: false,
            nearest: false,
        }
    }
    /// The mip currently shown, when decoded.
    pub fn shown(&self) -> Option<&Rgba> {
        self.mips
            .get(self.mip.min(self.mips.len().saturating_sub(1)))
    }
}

/// How the compare texture shares the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompareMode {
    #[default]
    SideBySide,
    Blink,
    Slider,
}

/// The other source's version of the selected texture,
/// decoded like the preview (all mips; channel/mip/zoom
/// controls apply to both).
pub struct TextureCompare {
    pub location: String,
    /// "vanilla (base game)" / "mod <id>".
    pub other_label: String,
    pub handle: Option<egui::TextureHandle>,
    pub mips: Vec<Rgba>,
    pub note: String,
    /// Total set bytes, both sides, for the size diff.
    pub other_total: u64,
    pub current_total: u64,
    pub mode: CompareMode,
    /// Slider divider position, 0..=1 of viewport width.
    pub slider: f32,
    /// Blink shows the other texture while true.
    pub blink_other: bool,
    pub view_dirty: bool,
}

impl TextureCompare {
    pub fn shown(&self, mip: usize) -> Option<&Rgba> {
        self.mips.get(mip.min(self.mips.len().saturating_sub(1)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

/// Localization type filter: was a magic string ("All Attributes" /
/// "Only with Item" / an attribute hint name).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LangTypeFilter {
    #[default]
    All,
    OnlyWithItem,
    Attr(&'static str),
}

impl LangTypeFilter {
    pub const fn label(self) -> &'static str {
        match self {
            LangTypeFilter::All => "All Attributes",
            LangTypeFilter::OnlyWithItem => "Only with Item",
            LangTypeFilter::Attr(hint) => hint,
        }
    }
}

/// Whether a copied bundle keeps its ids or gets fresh ones
/// (was a bare bool threaded through modal + copy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundleIds {
    KeepOriginal,
    AssignNew,
}

pub struct Toast {
    pub text: String,
    pub kind: ToastKind,
    pub born: Instant,
}

/// At most this many toasts on screen at once.
pub const MAX_TOASTS: usize = 12;

/// Info/success lifetime: normal for a lone toast, divided by
/// how many are visible — spamming ten popups makes the old
/// ones decay much faster instead of stacking up. Floored so
/// the newest is still readable.
pub fn toast_lifetime(visible: usize) -> f32 {
    (3.5 / visible.max(1) as f32).max(0.4)
}

/// Identical lines once, order kept: one modal body must
/// not repeat the same warning line (exact-text dedupe,
/// like warning toasts per page visit).
pub fn dedupe_lines<'a>(lines: impl Iterator<Item = &'a String>) -> Vec<&'a String> {
    let mut seen = std::collections::HashSet::new();
    lines.filter(|line| seen.insert(line.as_str())).collect()
}

/// Which offer the Check-mod-folder modal button picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModCheckAction {
    #[default]
    None,
    Fix,
    Convert,
}

/// PTF conversion offer inside the check modal: the exact
/// dry-run plan lines plus the user's removals choice.
/// Applying re-plans on the worker (folder may have
/// changed, and the checkbox changes the plan), so the
/// lines are a preview, never the applied plan itself.
pub struct ConvertOffer {
    pub game_dir: String,
    pub lines: Vec<String>,
    pub actionable: usize,
    /// `--removals drop` spelling: convert tables that
    /// remove vanilla rows anyway. Delete-all tables stay
    /// whole regardless (core enforces).
    pub drop_removals: bool,
}

/// Fix and/or convert offers for one checked folder.
pub struct ModCheckOffer {
    pub folder: PathBuf,
    pub fix_entries: Vec<String>,
    pub convert: Option<ConvertOffer>,
}

pub enum Modal {
    Confirm {
        title: String,
        body: String,
        action: ConfirmAction,
    },
    Message {
        title: String,
        body: String,
    },
    /// Check mod folder report; `offer` carries the PTF fix
    /// entries and/or the PTF conversion plan computed on
    /// the check worker — the modal buttons pick which one
    /// runs, originals backed up either way.
    ModCheck {
        title: String,
        body: String,
        offer: Option<ModCheckOffer>,
        action: ModCheckAction,
    },
    AddToMod {
        // Owned snapshot: the modal outlives the frame that opened
        // it and must copy what was shown, even if the pool changes
        // behind it — no lifetime can express that.
        item: ModItem,
        selected: usize,
    },
    AddBundleToMod {
        items: Vec<ModItem>,
        selected: usize,
        ids: BundleIds,
    },
    RestoreMod {
        entries: Vec<PathBuf>,
        selected: usize,
    },
    Whitelist {
        entries: Vec<(String, bool)>,
    },
    UpdateAvailable(Release),
    ExportCheck {
        mod_index: usize,
        body: String,
        errors: usize,
        warnings: usize,
    },
    /// "Files that will change" preview before a clean export.
    ExportPreview {
        mod_index: usize,
        body: String,
    },
    /// Export-as preview: destination + warnings computed
    /// before anything is written.
    ExportAsPreview {
        mod_index: usize,
        dest: PathBuf,
        body: String,
    },
    /// Over-1 GiB mod(s) about to load into memory: exact
    /// sizes + RAM implication, confirm is "I know what
    /// I'm doing", cancel leaves mods at metadata level
    /// and the triggering action does not proceed.
    /// Native (ASI/DLL) mods found in the game folder:
    /// layout list with per-entry enable/disable (rename,
    /// confirmed) and INI edit. Recognition only.
    NativeMods {
        report: modforge_core::native_mod::NativeReport,
        action: NativeAction,
    },
    /// INI config text editor (comments preserved because
    /// the text itself is edited; save backs up first).
    NativeIni {
        path: PathBuf,
        text: String,
    },
    LargeModLoad {
        body: String,
        /// (mod id, pak + loose bytes) confirmed by this popup.
        mods: Vec<(String, u64)>,
        action: LargeLoadAction,
    },
}

/// One over-limit mod for the size-guard popup.
pub struct LargeModInfo {
    pub id: String,
    pub title: String,
    /// Pak + loose bytes a full load would hold.
    pub pak_bytes: u64,
    pub largest_pak: Option<(String, u64)>,
}

/// What proceeds once over-limit mods are confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LargeLoadAction {
    EnsureMod {
        index: usize,
        then: Option<PendingModAction>,
    },
    MergeAnalyze,
    LoadAllKinds,
    /// Sync mutation refused: confirm loads the mod,
    /// the user repeats the click on the loaded pool.
    LoadOnly {
        index: usize,
    },
}

/// What the native-mods modal was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeAction {
    None,
    Toggle { path: PathBuf, enable: bool },
    EditIni(PathBuf),
}

#[derive(Debug, Clone)]
pub enum ConfirmAction {
    DeleteMod(usize),
    DeleteItem {
        mod_index: usize,
        // Owned snapshot for exact-equality retain + id toast;
        // boxed so the enum stays pointer-sized.
        item: Box<ModItem>,
    },
    DeleteStormRule(usize),
    DiscardAndGo(Page),
    /// Discard the dirty state blocking `App::pending_discard`
    /// and then perform that pending open/reload/switch.
    DiscardPending,
    QuitAnyway,
    /// Export/install confirmed despite KCD2 running (file locks).
    ExportAnyway {
        index: usize,
        incomplete: IncompleteLoadGate,
    },
    ExportAsAnyway {
        index: usize,
        dest: PathBuf,
        incomplete: IncompleteLoadGate,
    },
    InstallAnyway(Vec<PathBuf>),
    EmptyTrash,
    ClearBackups,
    /// Clone/extract overwriting an existing file (payload
    /// parked in `App::pending_write`).
    OverwriteFile,
    /// GLB export overwriting an existing file (request
    /// parked in `App::pending_model_export`).
    OverwriteGlb,
    /// Texture replace confirmed (encoded plan parked in
    /// `App::pending_texture_replace`); reload the Textures
    /// index afterwards when the destination is its source.
    ReplaceTexture {
        reload_after: bool,
    },
    /// Rename one native binary on/off (exact paths were
    /// named in the confirm body).
    NativeToggle {
        path: PathBuf,
        enable: bool,
    },
    /// Point HotPak's `Paks=` at one pak (old value named
    /// in the confirm body; INI backed up on write).
    HotPakPoint {
        ini: PathBuf,
        pak: PathBuf,
    },
}

/// lives here (not in `ConfirmAction`) because it can carry a
/// whole item; cancelling the modal clears it.
pub enum PendingDiscard {
    OpenItemEditor(ModItem, Option<usize>),
    OpenLangEditorItem(ModItem),
    OpenLangEditorStandalone(String, String),
    /// (item, source, duplicate occurrence in its file)
    OpenSingleRawItem(ModItem, Option<usize>, usize),
    /// (key, value, language, source)
    OpenSingleRawLang(String, String, Language, Option<usize>),
    /// (index, expected inner path — verified on confirm:
    /// a load landing behind the modal must not open a
    /// different script than the one clicked)
    OpenScript(usize, String),
    ReloadScripts,
    OpenModEdit(usize),
    OpenSettings,
    NewMod,
    LoadMaterials(PathBuf, String),
    /// (path, label, index target, kind, list slot)
    LoadFiles(PathBuf, String, FilesTarget, BrowserKind),
    LoadAdb(PathBuf, String),
    /// (index, index target, kind, list slot, expected
    /// source, expected inner path — verified on confirm)
    OpenFile(usize, FilesTarget, BrowserKind, String, String),
}

/// What to do once a metadata-only mod's pools finish
/// loading on a worker (export preview must never run
/// from an unloaded pool). By mod id: indices can shift
/// while the job runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingModAction {
    Export(String),
    ExportAs(String),
}

/// Outcome of asking for a mod's pools: already full
/// (proceed now), loading on a worker (the continuation
/// runs when it lands), or refused because another job
/// is busy (the busy toast already showed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModLoadStart {
    AlreadyFull,
    Started,
    Refused,
}

/// Window-close lifecycle: unsaved-changes guard, then confirmed close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseState {
    Open,
    Closing,
}

pub struct FilterKey {
    pub generation: u64,
    pub source: Option<usize>,
    pub entry: Option<&'static modforge_core::model::ItemEntry>,
    pub search: String,
}

impl PartialEq for FilterKey {
    fn eq(&self, other: &Self) -> bool {
        self.generation == other.generation
            && self.source == other.source
            && self.search == other.search
            && self.entry.map(std::ptr::from_ref) == other.entry.map(std::ptr::from_ref)
    }
}
impl Eq for FilterKey {}

#[derive(Clone, PartialEq, Eq)]
pub struct BundleKey {
    pub generation: u64,
    pub source: Option<usize>,
    pub class: &'static str,
    pub id: String,
}

/// One localization row: key, value, and every referencing item as
/// (attribute name, class, label, id) for the Related section.
pub type LangRow = (String, String, Vec<(String, &'static str, String, String)>);
pub type LangRows = Vec<LangRow>;
/// Cache key for localization base rows: (generation, source,
/// language). Search and type filter are NOT in the key:
/// filtering is a separate index cache, so a keystroke or
/// filter change no longer rebuilds (and re-clones) tens of
/// thousands of rows.
pub type LangCacheKey = (u64, Option<usize>, Language);

/// One entry in the item navigation history: which mod (None = base
/// game), which class, which id. Stored by mod id, not index, so it
/// survives rescans (session-only, never persisted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemHistoryEntry {
    pub mod_id: Option<String>,
    pub class: String,
    pub id: String,
}

/// One unified navigation-history entry: page + Browser
/// kind + selected row identity (item by mod id, other
/// kinds by `SelectionId` + pointed source). Covers every
/// page, in-memory only, cleared on close. Back/forward
/// restores the row, not just the kind; a row that is gone
/// after its kind loaded drops the entry, an unloaded kind
/// lands on its Load button with the selection pending —
/// never a namesake from another source.
#[derive(Debug, Clone)]
pub struct NavEntry {
    pub page: Page,
    pub kind: BrowserKind,
    pub item: Option<ItemHistoryEntry>,
    /// Selected row of the current Browser kind (Browser
    /// page only; entity selection for the Scripts
    /// Entities tab). Item rows also fill `item` (mod-id
    /// keyed, rescan-proof).
    pub selection: Option<SelectionId>,
    /// Pointed source of that kind when recorded. Mod
    /// indices are remapped by mod id on rescan
    /// (`remap_after_rescan`), like every stored source.
    pub source: Option<PageSource>,
    /// Page scroll offset when this entry was left;
    /// restored on history back/forward (Mods list keeps
    /// its place). Not part of location identity.
    pub scroll: f32,
}

impl PartialEq for NavEntry {
    fn eq(&self, other: &Self) -> bool {
        self.page == other.page
            && self.kind == other.kind
            && self.item == other.item
            && self.selection == other.selection
            && self.source == other.source
    }
}
impl Eq for NavEntry {}

/// Whether the KCD2-running warning still has to be asked about
/// before an export/install. Passed as a parameter (not stored on
/// `App`) so a confirmation can never stay armed for a later,
/// unrelated action: the confirm modal re-enters the entry point
/// with `Confirmed`, and that value dies with the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameRunningGate {
    /// Ask first if KCD2 is running.
    Ask,
    /// The user just confirmed in the modal; proceed.
    Confirmed,
}

/// Whether an incomplete mod load (skipped unreadable pak
/// entries) was confirmed in the export preview, which is
/// the only path allowed to export such a mod.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncompleteLoadGate {
    Refuse,
    ConfirmedInPreview,
}

/// One place unsaved work can live. `App::dirty_sources` is
/// the single enumeration: quit guard, recovery snapshot and
/// discard clearing all derive from it, so a new editor/page
/// cannot be guarded on quit but missing from recovery (the
/// old `has_unsaved` vs `recovery_dirty` disagreement, where
/// materials/files/textures/adb/mod-form/settings/unexported
/// blocked quit but were absent from the panic dump).
#[derive(Debug, Clone, Copy, PartialEq, Eq, const_enum::VariantName)]
pub enum DirtySource {
    #[name = "unexported mods"]
    Unexported,
    #[name = "item editor"]
    ItemEditor,
    #[name = "localization editor"]
    LangEditor,
    #[name = "STORM editor"]
    StormEditor,
    #[name = "single-row raw editor"]
    SingleRawEditor,
    #[name = "Lua script"]
    Scripts,
    #[name = "materials"]
    Materials,
    #[name = "files"]
    Files,
    #[name = "textures"]
    Textures,
    #[name = "adb"]
    Adb,
    #[name = "config"]
    Config,
    #[name = "mod form"]
    ModForm,
    #[name = "settings"]
    Settings,
    #[name = "loadout"]
    Loadouts,
}

impl DirtySource {
    /// The modal editors `navigate_back` discards.
    pub const fn is_editor(self) -> bool {
        matches!(
            self,
            DirtySource::ItemEditor
                | DirtySource::LangEditor
                | DirtySource::StormEditor
                | DirtySource::SingleRawEditor
        )
    }
}

/// Bitset of [`DirtySource`]s: computed per frame on the
/// recovery path, so no allocation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirtySources(u16);

impl DirtySources {
    pub const fn contains(self, source: DirtySource) -> bool {
        self.0 & (1 << source as u16) != 0
    }
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
    pub fn any_editor(self) -> bool {
        DirtySource::ALL
            .into_iter()
            .any(|s| s.is_editor() && self.contains(s))
    }
    pub fn iter(self) -> impl Iterator<Item = DirtySource> {
        DirtySource::ALL
            .into_iter()
            .filter(move |s| self.contains(*s))
    }
    pub(super) const fn set(&mut self, source: DirtySource, dirty: bool) {
        if dirty {
            self.0 |= 1 << source as u16;
        }
    }
}
