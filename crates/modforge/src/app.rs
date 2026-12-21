//! App shell: sidebar navigation, toasts, modals, background jobs.
//! Palette and page set mirror the Swing version; window chrome is native
//! (the Swing custom title bar broke Wayland/macOS conventions).

use modforge_core::conflicts::{ConflictPrefs, ConflictReport, ScanResult};
use modforge_core::image::KcdPrefs;
use modforge_core::language::Language;
use modforge_core::model::{ModData, ModItem};
use modforge_core::mods::Loadouts;
use modforge_core::pak::Collected as _;
use modforge_core::services::Forge;
use modforge_core::update::Release;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

use crate::jobs::run_job_catching;
pub use crate::jobs::{ExportDone, JobMsg, JobRecovery, ScriptsPayload};

mod modal;
mod nav;
mod shell;

use nav::splash;
use shell::system_cjk_fonts;
pub use shell::{apply_theme, install_fonts, open_in_browser, open_in_file_manager};

pub const BG: egui::Color32 = egui::Color32::from_rgb(0x1e, 0x1e, 0x2e);
pub const SURFACE: egui::Color32 = egui::Color32::from_rgb(0x18, 0x18, 0x25);
pub const TITLEBAR: egui::Color32 = egui::Color32::from_rgb(0x11, 0x11, 0x1b);
pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x89, 0xb4, 0xfa);
pub const TEXT: egui::Color32 = egui::Color32::from_rgb(0xcd, 0xd6, 0xf4);
pub const MUTED: egui::Color32 = egui::Color32::from_rgb(0x6c, 0x6f, 0x85);
pub const DANGER: egui::Color32 = egui::Color32::from_rgb(0xf3, 0x8b, 0xa8);
pub const SUCCESS: egui::Color32 = egui::Color32::from_rgb(0xa6, 0xe3, 0xa1);
pub const WARNING: egui::Color32 = egui::Color32::from_rgb(0xf9, 0xe2, 0xaf);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "legacy per-kind variants are navigate() redirect targets; the sidebar lists Browser only"
)]
pub enum Page {
    Home,
    Mods,
    ModEdit,
    ItemEdit,
    /// STORM editor page (a real editor, not a Browser kind;
    /// Browser Storm is the browse list that opens it).
    Storm,
    LangEdit,
    Archive,
    KcdConverter,
    Loadouts,
    Conflicts,
    Skin,
    Merge,
    Config,
    Settings,
    /// Unified browser over the files/items/storm/
    /// localization/textures/audio/materials/adb/scripts
    /// kinds (see `BrowserKind`). The old per-kind Page
    /// variants were deleted in Browser rework Phase 5:
    /// kinds are reached via `navigate_browser(kind)` /
    /// `goto`, never via a Page redirect.
    Browser,
}

impl Page {
    /// Every page, in declaration order (smoke tests render each).
    #[cfg(test)]
    pub const ALL: [Page; 15] = [
        Page::Home,
        Page::Mods,
        Page::ModEdit,
        Page::ItemEdit,
        Page::Storm,
        Page::LangEdit,
        Page::Archive,
        Page::KcdConverter,
        Page::Loadouts,
        Page::Conflicts,
        Page::Skin,
        Page::Merge,
        Page::Config,
        Page::Settings,
        Page::Browser,
    ];

    pub const fn title_key(self) -> &'static str {
        // in enum declaration order
        // Kind title keys (ui_items/ui_files/…) live in the
        // BrowserKind spec table, not here.
        [
            "ui_home",
            "ui_mods",
            "ui_mod_edit",
            "ui_item_edit",
            "ui_storm",
            "ui_localization_edit",
            "ui_archive_title",
            "ui_kcd_title",
            "ui_loadouts",
            "ui_conflicts",
            "ui_skin",
            "ui_merge",
            "ui_config",
            "ui_settings",
            "ui_browser",
        ][self as usize]
    }
}

/// What the unified Browser page is browsing. Each kind has
/// one list and one detail pane (typed section + collapsible
/// raw file section); there is no view mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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
    pub const ALL: [BrowserKind; 9] = [
        BrowserKind::Files,
        BrowserKind::Items,
        BrowserKind::Storm,
        BrowserKind::Localization,
        BrowserKind::Textures,
        BrowserKind::Audio,
        BrowserKind::Materials,
        BrowserKind::Adb,
        BrowserKind::Scripts,
    ];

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
    pub source: crate::pages::PageSource,
}

/// One list's UI state, same shape for every kind: where
/// the selector points (changing it loads nothing), search
/// and type filter text, and the selection by identity.
#[derive(Default, Clone)]
pub struct ListState {
    /// Selector value; loading it is a deliberate click.
    pub pointed: crate::pages::PageSource,
    /// Selector value parked behind a dirty-discard
    /// confirm; applied when the load actually starts so
    /// cancelling keeps the selector on the loaded source.
    pub pending_source: Option<crate::pages::PageSource>,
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
        source: crate::pages::PageSource,
    },
    Loaded {
        source: crate::pages::PageSource,
    },
    /// Data for another source is loaded; the selector
    /// points elsewhere and Load would switch.
    PointedElsewhere {
        loaded: crate::pages::PageSource,
        pointed: crate::pages::PageSource,
    },
}

impl LoadState {
    pub fn derive(
        pointed: &crate::pages::PageSource,
        loaded: Option<&crate::pages::PageSource>,
        loading: Option<&crate::pages::PageSource>,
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

/// What sources a kind's selector accepts. Items/Storm/
/// Localization/Scripts take base game or a mod only (their
/// data lives in the forge pool / mod folder); file-backed
/// kinds also open a folder/pak/file directly (`Custom`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceCapabilities {
    pub base_game: bool,
    pub mod_: bool,
    pub custom: bool,
}

/// One row of the kind spec table: everything that answers
/// "what is this kind" without a match smeared across
/// navigation, state and scaffold code. Dispatch that
/// genuinely differs (load/collect, row render, detail)
/// stays as match arms in one place each.
pub struct KindSpec {
    pub title_key: &'static str,
    /// One-line scaffold note.
    pub note: &'static str,
    /// First-visit type-filter preset for the kind's own
    /// list (Textures DDS only; empty elsewhere).
    pub default_type_filter: &'static str,
    pub sources: SourceCapabilities,
    /// Ctrl+F search field id for the kind's list.
    pub search_id: &'static str,
}

const FILE_SOURCES: SourceCapabilities = SourceCapabilities {
    base_game: true,
    mod_: true,
    custom: true,
};
const POOL_SOURCES: SourceCapabilities = SourceCapabilities {
    base_game: true,
    mod_: true,
    custom: false,
};

pub const KIND_SPECS: [KindSpec; 9] = [
    KindSpec {
        title_key: "ui_files",
        note: "Every file in the paks; preview, edit XML, clone into a mod.",
        default_type_filter: "",
        sources: FILE_SOURCES,
        search_id: "files_search",
    },
    KindSpec {
        title_key: "ui_items",
        note: "Items, perks, buffs and table rows; references are clickable.",
        default_type_filter: "",
        sources: POOL_SOURCES,
        search_id: "item_search",
    },
    KindSpec {
        title_key: "ui_storm",
        note: "STORM documents; opening a row reaches the STORM editor.",
        default_type_filter: "",
        sources: POOL_SOURCES,
        search_id: "item_search",
    },
    KindSpec {
        title_key: "ui_localization",
        note: "Localization keys; related rows jump to their items.",
        default_type_filter: "",
        sources: POOL_SOURCES,
        search_id: "lang_search",
    },
    KindSpec {
        title_key: "ui_textures",
        note: "DDS textures with split-set preview; clone carries the whole set.",
        default_type_filter: "dds,dds.*,tif,tiff",
        sources: FILE_SOURCES,
        search_id: "files_search",
    },
    KindSpec {
        title_key: "ui_audio",
        note: "Browse and play audio; waveform seek, Space pauses.",
        default_type_filter: "",
        sources: FILE_SOURCES,
        search_id: "audio_search",
    },
    KindSpec {
        title_key: "ui_materials",
        note: "Browse and edit .mtl materials.",
        default_type_filter: "",
        sources: FILE_SOURCES,
        search_id: "materials_search",
    },
    KindSpec {
        title_key: "ui_adb",
        note: "Browse and edit .adb Mannequin animation databases.",
        default_type_filter: "",
        sources: FILE_SOURCES,
        search_id: "adb_search",
    },
    KindSpec {
        title_key: "ui_scripts",
        note: "Browse and edit Lua scripts and .ent entities.",
        default_type_filter: "",
        sources: POOL_SOURCES,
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
    Found(modforge_core::files::IndexedFile),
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
    pub const fn entry(&self) -> Option<&modforge_core::files::IndexedFile> {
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
            pending_selection: None,
            row_raw: None,
            list_visible: None,
            list_scroll: None,
        }
    }
}

/// One decoded texture preview: `handle` is `None` when the
/// decode failed, with the reason in `note`.
pub struct TexturePreview {
    pub location: String,
    pub handle: Option<egui::TextureHandle>,
    pub width: u32,
    pub height: u32,
    pub note: String,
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
    /// Files page: clone/extract overwriting an existing file
    /// (payload parked in `FilesState::pending_write`).
    OverwriteFile,
}

/// lives here (not in `ConfirmAction`) because it can carry a
/// whole item; cancelling the modal clears it.
pub enum PendingDiscard {
    OpenItemEditor(ModItem, Option<usize>),
    OpenLangEditorItem(ModItem),
    OpenLangEditorStandalone(String, String),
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

/// Window-close lifecycle: unsaved-changes guard, then confirmed close.
/// (Was two bools with four combinations, two of them meaningless.)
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
    pub source: Option<crate::pages::PageSource>,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirtySource {
    Unexported,
    ItemEditor,
    LangEditor,
    StormEditor,
    Scripts,
    Materials,
    Files,
    Textures,
    Adb,
    Config,
    ModForm,
    Settings,
}

impl DirtySource {
    pub const ALL: [DirtySource; 12] = [
        DirtySource::Unexported,
        DirtySource::ItemEditor,
        DirtySource::LangEditor,
        DirtySource::StormEditor,
        DirtySource::Scripts,
        DirtySource::Materials,
        DirtySource::Files,
        DirtySource::Textures,
        DirtySource::Adb,
        DirtySource::Config,
        DirtySource::ModForm,
        DirtySource::Settings,
    ];
    /// Stable label for the recovery dump / tests.
    pub const fn label(self) -> &'static str {
        match self {
            DirtySource::Unexported => "unexported mods",
            DirtySource::ItemEditor => "item editor",
            DirtySource::LangEditor => "localization editor",
            DirtySource::StormEditor => "STORM editor",
            DirtySource::Scripts => "Lua script",
            DirtySource::Materials => "materials",
            DirtySource::Files => "files",
            DirtySource::Textures => "textures",
            DirtySource::Adb => "adb",
            DirtySource::Config => "config",
            DirtySource::ModForm => "mod form",
            DirtySource::Settings => "settings",
        }
    }
    /// The three modal editors `navigate_back` discards.
    pub const fn is_editor(self) -> bool {
        matches!(
            self,
            DirtySource::ItemEditor | DirtySource::LangEditor | DirtySource::StormEditor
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
    const fn set(&mut self, source: DirtySource, dirty: bool) {
        if dirty {
            self.0 |= 1 << source as u16;
        }
    }
}

pub struct App {
    pub forge: Option<Forge>,
    /// GUI strings, owned here (not core `Forge`): parsed
    /// lazily for the configured language + English on
    /// forge-ready, so headless `Forge::new` parses nothing.
    /// `None` while the splash shows; `t` falls back to the key.
    pub ui: Option<modforge_core::localization::UiStrings>,
    /// Append-only log in the config dir, for bug reports. Every
    /// toast is mirrored here; write failures are swallowed.
    pub log: modforge_core::log::LogFile,
    /// Last time the dirty-editor recovery snapshot was refreshed
    /// (throttled; see `refresh_recovery_snapshot`).
    pub recovery_refreshed: Option<Instant>,
    /// Cached KCD2-running detection for the Launch button:
    /// process scans are too expensive per frame, so the
    /// home page rechecks at most every two seconds.
    pub game_running_checked: Option<(Instant, bool)>,
    /// Whether a snapshot is currently registered in the shared
    /// recovery slot, so clearing happens once, not per frame.
    pub recovery_registered: bool,
    pub page: Page,
    pub source_page: Page,
    pub browser: BrowserState,
    pub toasts: Vec<Toast>,
    pub modal: Option<Modal>,
    pub pending_discard: Option<PendingDiscard>,
    /// True only while a confirmed discard action runs:
    /// guards let it through without pre-clearing dirty
    /// flags, so a failed/refused action leaves the dirty
    /// state (and its protection) intact.
    pub discard_confirmed: bool,
    pub tx: Sender<JobMsg>,
    pub rx: Receiver<JobMsg>,
    pub busy: Option<String>,
    /// Mod install/restore finished inside a busy job: rescan
    /// once that job's JobDone clears busy (spawning from the
    /// result handler itself would be refused as busy).
    pub pending_rescan_mods: bool,
    /// Reload-all requested while another job was busy (e.g.
    /// settings save rescanning mods and reloading for icons):
    /// runs when busy clears instead of being dropped.
    pub pending_reload_all: bool,
    /// Load lifecycle gates for game data / mods / language
    /// (source+generation tokens in job messages; unload or a
    /// newer load makes an in-flight result stale).
    pub game_gate: crate::pages::LoadGate<String>,
    pub mods_gate: crate::pages::LoadGate<String>,
    pub lang_gate: crate::pages::LoadGate<Language>,
    /// egui context clone for waking the UI when a background job
    /// finishes (set at startup, refreshed every frame).
    pub egui_ctx: Option<egui::Context>,
    /// Last slow-frame log line, throttling frame-time logging
    /// to at most one entry per second.
    pub last_slow_frame_log: Option<Instant>,
    /// Central-panel size from the current frame. Pages live inside a
    /// vertical ScrollArea (whose content height is not the viewport),
    /// so list heights derive from this instead of fixed caps that
    /// ignored window resizes.
    pub page_width: f32,
    pub page_height: f32,

    // mods / mod edit
    pub edit_mod: Option<usize>,
    /// Mod ids with in-memory edits not yet exported to disk,
    /// each stamped with the generation of its latest edit:
    /// an export snapshots the generation at start and its
    /// completion clears the flag only if no edit landed
    /// meanwhile.
    pub unexported: std::collections::HashMap<String, u64>,
    pub unexported_generation: u64,
    pub close_state: CloseState,
    pub recent: modforge_core::mods::RecentMods,
    pub mod_search: String,
    /// Mods-page version-check input (top-right), prefilled
    /// from Steam news when web access is enabled.
    pub version_check_input: String,
    /// Prefill fetch already spawned (once per session).
    pub version_check_fetch_started: bool,
    pub mod_form: crate::pages::ModForm,
    // Items/Storm/Localization list state (source, search,
    // type filter, selection) lives in `browser.kinds`.
    /// Unified session-only navigation history (all pages):
    /// cleared on app close, never persisted.
    pub nav_history: Vec<NavEntry>,
    pub nav_history_pos: Option<usize>,
    /// Suppress recording while applying a history entry or
    /// while navigate() composes a kind switch + page switch.
    pub nav_suppress: bool,
    /// Last rendered page scroll offset (the shared page
    /// ScrollArea), captured into the current history
    /// entry when leaving it.
    pub page_scroll_offset: f32,
    /// Scroll offset to re-apply after a history jump,
    /// with frames remaining (content height can settle
    /// over a few frames, clamping a one-shot restore).
    pub pending_scroll_restore: Option<(f32, u8)>,
    /// Icon textures by (source, icon id); `None` is a cached miss, so
    /// items without art do not rescan every icon on every frame.
    pub icon_cache: std::collections::HashMap<
        Option<usize>,
        std::collections::HashMap<String, Option<egui::TextureHandle>>,
    >,
    /// Bumped whenever item data may have changed; cache keys include it
    /// so stale filter/bundle results are unrepresentable.
    pub items_generation: u64,
    pub filter_cache: Option<(FilterKey, crate::pages::IndexRows)>,
    pub bundle_cache: Option<(BundleKey, modforge_core::relations::BundlePositions)>,
    pub direct_bundle_cache: Option<(BundleKey, modforge_core::relations::BundlePositions)>,
    /// Relation index over the current pool, built once per data
    /// generation (rebuilding per selection was the item-open hitch).
    pub relation_cache: Option<crate::pages::RelationCache>,
    /// (generation, source) a relation-index worker is
    /// building; detail shows a loading placeholder meanwhile.
    pub relation_pending: Option<(u64, Option<usize>)>,
    pub detail_cache: Option<crate::pages::ItemDetailCache>,
    // editors
    pub item_editor: Option<crate::editors::ItemEditor>,
    pub lang_editor: Option<crate::editors::LangEditor>,
    pub storm_editor: Option<crate::editors::StormEditor>,
    // Localization list state lives in `browser.kinds`;
    // only its row caches stay here.
    /// Cached localization rows; rebuilding them scans every item and
    /// clones every string, which at base-game scale ran per frame and
    /// made the page crawl. Key: (generation, source, language, type
    /// filter, search).
    pub lang_cache: Option<(LangCacheKey, LangRows)>,
    /// Search/type-filtered indices into the base rows, keyed
    /// by (search text, type filter); cleared whenever base
    /// rows rebuild.
    pub lang_filtered: Option<((String, LangTypeFilter), crate::pages::IndexRows)>,
    // settings form
    pub settings: crate::pages::SettingsForm,
    /// Materials/Audio startup auto-load already triggered
    /// (on_forge_ready also runs on reload; only auto-load once).
    pub startup_autoload_done: bool,
    /// Update-check opt-out as last read/written (`None` = not read
    /// yet; settings page loads it once, toggle persists at once).
    pub update_check_enabled: Option<bool>,
    /// Cached (Trash, Backups) disk usage `(bytes, files)` for the
    /// settings page; computed on first show, refreshed after an
    /// empty/clear or via its Refresh button — never walked per frame.
    pub settings_usage: Option<((u64, usize), (u64, usize))>,
    pub audio: crate::pages::AudioState,
    pub materials: crate::pages::MaterialsState,
    /// Shared file index/detail (Files kind + raw sections).
    pub files: crate::pages::FilesState,
    /// Textures kind's own index/detail, independent of
    /// Files: loading/unloading one never affects the
    /// other. Bodies take a `FilesTarget` instead of
    /// swapping this into `files`.
    pub textures: crate::pages::FilesState,
    pub adb: crate::pages::AdbState,
    pub skin: crate::pages::SkinState,
    pub merge: crate::pages::MergeState,
    pub scripts: crate::pages::ScriptsState,
    pub config_doc: Option<modforge_core::cfg::CfgDocument>,
    pub config_path: Option<PathBuf>,
    pub config_dirty: bool,
    pub config_history: crate::editors::History<modforge_core::cfg::CfgDocument>,
    pub config_search: String,
    pub config_catalog_search: String,
    /// None = all categories (was the magic string "All").
    pub config_catalog_category: Option<&'static str>,
    pub config_selected: Option<usize>,
    pub config_selected_catalog: Option<String>,
    pub config_issues_only: bool,
    pub config_duplicates_only: bool,
    pub config_add_comments: bool,
    pub config_dump: Vec<modforge_core::cfg::DumpedCvar>,
    pub config_dump_path: Option<PathBuf>,
    pub config_merge_open: bool,
    pub config_merge_decisions:
        std::collections::HashMap<String, crate::pages::ConfigDuplicateDecision>,
    pub config_merge_expanded: std::collections::HashSet<usize>,
    pub config_cache: crate::pages::ConfigCache,
    // archive / convert / kcd
    pub archive: crate::pages::ArchiveState,
    pub kcd: KcdPrefs,
    pub kcd_log: Vec<String>,
    // loadouts / conflicts
    pub loadouts: Loadouts,
    pub loadout_slot: modforge_core::mods::LoadoutSlot,
    pub loadout_available_sel: Option<String>,
    pub loadout_active_sel: Option<String>,
    /// Buff sums for the active loadout, keyed by (generation, ids):
    /// recomputing scanned every item of every active mod per frame.
    pub loadout_sums_cache: Option<(u64, Vec<String>, Vec<modforge_core::mods::BuffParamSum>)>,
    pub conflict_prefs: ConflictPrefs,
    pub conflict_scan: Option<ScanResult>,
    pub conflict_report: Option<ConflictReport>,
    /// Bumped on every report refresh; keys merge-page
    /// overlap caching.
    pub conflict_report_gen: u64,
    pub conflict_text: String,
}

macro_rules! toast_methods {
    () => {
        toast_methods!(@one info, info_key, Info);
        toast_methods!(@one success, success_key, Success);
        toast_methods!(@one warn, warn_key, Warning);
        toast_methods!(@one error, error_key, Error);
    };
    (@one $name:ident, $keyed:ident, $kind:ident) => {
        pub fn $name(&mut self, text: String) {
            self.toast(ToastKind::$kind, text);
        }
        /// Keyed variant: translate then toast in one call.
        pub fn $keyed(&mut self, key: &str, args: &[&str]) {
            let msg = self.tf(key, args);
            self.$name(msg);
        }
    };
}

/// Borrowed translation from the strings field alone, so a
/// page can hold label `Cow`s while mutating another `App`
/// field (the pre-cloned `labels[N]` arrays this replaced
/// allocated every label every frame).
pub fn tr_of<'a>(
    ui: Option<&'a modforge_core::localization::UiStrings>,
    lang: Language,
    key: &'a str,
) -> std::borrow::Cow<'a, str> {
    match ui {
        Some(ui) => ui.get_ref(lang, key),
        None => std::borrow::Cow::Borrowed(key),
    }
}

impl App {
    /// App with default presentation state and no data loaded.
    /// `new` adds boot/font threads and recovery notice; tests
    /// use this directly so no thread touches the real config dir.
    fn blank(
        ctx: &egui::Context,
        tx: Sender<JobMsg>,
        rx: Receiver<JobMsg>,
        log: modforge_core::log::LogFile,
    ) -> App {
        App {
            forge: None,
            ui: None,
            log,
            recovery_refreshed: None,
            game_running_checked: None,
            recovery_registered: false,
            page: Page::Home,
            source_page: Page::Home,
            browser: BrowserState::default(),
            toasts: Vec::new(),
            modal: None,
            pending_discard: None,
            discard_confirmed: false,
            tx,
            rx,
            busy: None,
            pending_rescan_mods: false,
            pending_reload_all: false,
            game_gate: Default::default(),
            mods_gate: Default::default(),
            lang_gate: Default::default(),
            egui_ctx: Some(ctx.clone()),
            last_slow_frame_log: None,
            page_width: 1100.0,
            page_height: 760.0,
            edit_mod: None,
            unexported: Default::default(),
            unexported_generation: 0,
            close_state: CloseState::Open,
            recent: Default::default(),
            mod_search: String::new(),
            version_check_input: String::new(),
            version_check_fetch_started: false,
            mod_form: Default::default(),
            nav_history: Vec::new(),
            nav_history_pos: None,
            nav_suppress: false,
            page_scroll_offset: 0.0,
            pending_scroll_restore: None,
            icon_cache: Default::default(),
            items_generation: 0,
            filter_cache: None,
            bundle_cache: None,
            direct_bundle_cache: None,
            relation_cache: None,
            relation_pending: None,
            detail_cache: None,
            item_editor: None,
            lang_editor: None,
            storm_editor: None,
            lang_cache: None,
            lang_filtered: None,
            settings: Default::default(),
            startup_autoload_done: false,
            update_check_enabled: None,
            settings_usage: None,
            audio: crate::pages::AudioState::default(),
            materials: crate::pages::MaterialsState::default(),
            files: crate::pages::FilesState::default(),
            textures: crate::pages::FilesState::default(),
            adb: crate::pages::AdbState::default(),
            skin: crate::pages::SkinState::default(),
            merge: crate::pages::MergeState::default(),
            scripts: crate::pages::ScriptsState::default(),
            config_doc: None,
            config_path: None,
            config_dirty: false,
            config_history: crate::editors::History::default(),
            config_search: String::new(),
            config_catalog_search: String::new(),
            config_catalog_category: None,
            config_selected: None,
            config_selected_catalog: None,
            config_issues_only: false,
            config_duplicates_only: false,
            config_add_comments: true,
            config_dump: Vec::new(),
            config_dump_path: None,
            config_merge_open: false,
            config_merge_decisions: Default::default(),
            config_merge_expanded: Default::default(),
            config_cache: Default::default(),
            archive: Default::default(),
            kcd: KcdPrefs::default(),
            kcd_log: Vec::new(),
            loadouts: Loadouts::new(),
            loadout_slot: modforge_core::mods::LoadoutSlot::Save1,
            loadout_available_sel: None,
            loadout_active_sel: None,
            loadout_sums_cache: None,
            conflict_prefs: ConflictPrefs::default(),
            conflict_scan: None,
            conflict_report: None,
            conflict_report_gen: 0,
            conflict_text: String::new(),
        }
    }

    pub fn new(ctx: &egui::Context) -> App {
        apply_theme(ctx);
        // Embedded font subsets only, synchronously: discovering
        // and reading system CJK fonts (fc-match subprocesses,
        // font-dir scans, tens of MB of TTCs) used to delay the
        // first frame/splash. They load on a thread and swap in
        // via JobMsg::SystemFonts; the subsets cover UI text
        // meanwhile, so the swap only widens game-text coverage.
        install_fonts(ctx, Vec::new());
        let (tx, rx) = channel();
        let font_tx = tx.clone();
        let font_ctx = ctx.clone();
        std::thread::spawn(move || {
            let fonts = system_cjk_fonts();
            if !fonts.is_empty() {
                let _ = font_tx.send(JobMsg::SystemFonts(fonts));
                font_ctx.request_repaint();
            }
        });
        // boot services off the UI thread, splash meanwhile
        let tx2 = tx.clone();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            run_job_catching(
                &tx2,
                "Loading game data".to_owned(),
                false,
                JobRecovery::RestoreForge,
                move |tx| {
                    let mut forge = Forge::new(modforge_core::paths::config_dir());
                    forge.init();
                    let _ = tx.send(JobMsg::ForgeReady(Box::new(forge)));
                },
            );
            ctx2.request_repaint();
        });
        let config_dir = modforge_core::paths::config_dir();
        let log = modforge_core::log::LogFile::in_config_dir(&config_dir);
        log.session_header(modforge_core::update::app_version());
        let recovery_files = modforge_core::recovery::recovery_files(&config_dir);
        let mut app = Self::blank(ctx, tx, rx, log);
        // A previous crash dumped unsaved editor state: point at
        // it (toast + log), never auto-apply.
        if let Some(latest) = recovery_files.last() {
            app.warn(format!(
                "Recovery dump from a previous crash: {} ({} file(s) in the config dir; copy what you need back by hand, then delete)",
                latest.display(),
                recovery_files.len()
            ));
        }
        app
    }

    /// The loaded game/mod data. Invariant: `App::ui` renders only
    /// the splash screen while `forge` is `None` (loading) and
    /// returns before any page/action runs, so every caller here
    /// already has data. This accessor is the single place that
    /// relies on it; code reachable during loading uses
    /// `self.forge.as_ref()` / `let Some(..) else` instead.
    pub const fn forge(&self) -> &Forge {
        self.forge
            .as_ref()
            .expect("forge loaded before pages render (ui gates on splash)")
    }

    pub const fn forge_mut(&mut self) -> &mut Forge {
        self.forge
            .as_mut()
            .expect("forge loaded before pages render (ui gates on splash)")
    }

    pub fn t(&self, key: &str) -> String {
        self.tf(key, &[])
    }

    /// Borrowed `t` for per-frame labels (sidebar): no String
    /// allocation when the translation needs no substitution.
    pub(crate) fn ui_language(&self) -> Language {
        self.forge
            .as_ref()
            .map_or(Language::ENGLISH, |f| f.user_config.language)
    }

    pub fn tr<'a>(&'a self, key: &'a str) -> std::borrow::Cow<'a, str> {
        tr_of(self.ui.as_ref(), self.ui_language(), key)
    }
    pub fn tf(&self, key: &str, args: &[&str]) -> String {
        match &self.ui {
            Some(ui) => ui.get(self.ui_language(), key, args),
            None => key.to_owned(),
        }
    }

    /// Parse the configured language's UI strings if needed
    /// (forge-ready, settings save). Other locales stay
    /// unparsed until selected.
    pub fn ensure_ui_language(&mut self, lang: Language) {
        self.ui
            .get_or_insert_with(modforge_core::localization::UiStrings::default)
            .ensure(lang);
    }

    pub fn toast(&mut self, kind: ToastKind, text: String) {
        // Mirror every toast into the bug-report log.
        self.log.append(
            match kind {
                ToastKind::Info | ToastKind::Success => modforge_core::log::LogLevel::Info,
                ToastKind::Warning => modforge_core::log::LogLevel::Warn,
                ToastKind::Error => modforge_core::log::LogLevel::Error,
            },
            &text,
        );
        self.toasts.push(Toast {
            text,
            kind,
            born: Instant::now(),
        });
        // Cap visible toasts: drop oldest info/success first,
        // sticky warning/error only when nothing else can go
        // (they are mirrored into the log either way).
        while self.toasts.len() > MAX_TOASTS {
            let drop = self
                .toasts
                .iter()
                .position(|t| matches!(t.kind, ToastKind::Info | ToastKind::Success))
                .unwrap_or(0);
            self.toasts.remove(drop);
        }
    }
    toast_methods!();

    /// Error toast for a core error: typed kinds get a
    /// translated message, everything else its English text.
    pub fn error_core(&mut self, e: &modforge_core::error::Error) {
        use modforge_core::error::Error;
        match e {
            Error::DiskSpace {
                what,
                needed,
                free,
                path,
            } => {
                let needed = modforge_core::util::human_bytes(*needed);
                let free = modforge_core::util::human_bytes(*free);
                let path = path.display().to_string();
                self.error_key("ui_error_disk_space", &[what, &needed, &free, &path]);
            }
            Error::UnsafePath { name } => {
                self.error_key("ui_error_unsafe_path", &[name]);
            }
            Error::LimitExceeded { detail } => {
                self.error_key("ui_error_limit", &[detail]);
            }
            Error::Parse { file, detail } => {
                self.error_key("ui_error_parse", &[file, detail]);
            }
            _ => self.error(e.to_string()),
        }
    }

    /// Configured game dir, or warn (loadout wording) and None.
    pub fn game_dir_or_warn(&mut self) -> Option<String> {
        let game_dir = self.forge.as_ref()?.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            self.warn_key("ui_loadout_no_gamedir", &[]);
            None
        } else {
            Some(game_dir)
        }
    }

    /// Write `contents` atomically (temp + rename, parents
    /// created), toast success/error. Small click-triggered text
    /// writes stay synchronous — the return value drives reload /
    /// reselect sequencing — but a crash mid-write must not
    /// truncate the previous file.
    pub fn write_file_toast(
        &mut self,
        dest: &Path,
        contents: impl AsRef<[u8]>,
        success_msg: String,
    ) -> bool {
        match modforge_core::util::write_atomic(dest, contents.as_ref()) {
            Ok(()) => {
                self.success(success_msg);
                true
            }
            Err(e) => {
                self.error(e.to_string());
                false
            }
        }
    }

    pub fn confirm(&mut self, title: String, body: String, action: ConfirmAction) {
        self.modal = Some(Modal::Confirm {
            title,
            body,
            action,
        });
    }

    /// Gate for export/install: if KCD2 is running it may lock mod
    /// files (Windows), so ask first. Returns `true` to proceed —
    /// game not running, or `gate` is `Confirmed` (the user just
    /// said yes in the modal). On `false` a confirm modal is open
    /// whose action re-enters the entry point with `Confirmed`;
    /// cancelling it leaves nothing armed.
    /// KCD2 running, cached for two seconds (process scan
    /// is not per-frame work). Schedules the recheck repaint
    /// so the Launch button state tracks the game.
    pub fn game_running_cached(&mut self, ctx: &egui::Context) -> bool {
        let stale = self
            .game_running_checked
            .is_none_or(|(at, _)| at.elapsed() >= std::time::Duration::from_secs(2));
        if stale {
            self.game_running_checked = Some((
                Instant::now(),
                modforge_core::game_process::is_kcd2_running(),
            ));
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(2));
        self.game_running_checked
            .is_some_and(|(_, running)| running)
    }

    pub fn game_running_gate(&mut self, action: ConfirmAction, gate: GameRunningGate) -> bool {
        if gate == GameRunningGate::Confirmed {
            return true;
        }
        if !modforge_core::game_process::is_kcd2_running() {
            return true;
        }
        let title = self.t("ui_game_running_title");
        let body = self.t(match action {
            ConfirmAction::ExportAnyway { .. } | ConfirmAction::ExportAsAnyway { .. } => {
                "ui_game_running_export_confirm"
            }
            _ => "ui_game_running_install_confirm",
        });
        self.confirm(title, body, action);
        false
    }

    pub fn navigate(&mut self, page: Page) {
        if page == self.page {
            return;
        }
        self.source_page = self.page;
        self.page = page;
        self.record_nav();
        let title = self.t(page.title_key());
        self.info_key("ui_navigate_page", &[&title]);
    }

    /// Go to a Browser kind (Home "Open items", sidebar):
    /// the kind switch applies even when already on the
    /// Browser page, and loads nothing.
    pub fn navigate_browser(&mut self, kind: BrowserKind) {
        let before = self.nav_snapshot();
        let suppress = self.nav_suppress;
        self.nav_suppress = true;
        self.set_browser(kind);
        self.nav_suppress = suppress;
        if self.page == Page::Browser {
            if self.nav_snapshot() != before {
                self.record_nav();
            }
            return;
        }
        self.navigate(Page::Browser);
    }

    // ── Browser kind state accessors ─────────────────────────
    // Canonical per-kind list state lives in
    // `browser.kinds[kind]`; these helpers are the one place
    // that knows which extra variant / index slot a kind
    // uses, so bodies never swap state in and out.

    /// File index/detail slot for a target (shared Files
    /// index vs Textures' own), without swapping.
    pub const fn files_state(&self, target: FilesTarget) -> &crate::pages::FilesState {
        match target {
            FilesTarget::Shared => &self.files,
            FilesTarget::Textures => &self.textures,
        }
    }

    pub const fn files_state_mut(&mut self, target: FilesTarget) -> &mut crate::pages::FilesState {
        match target {
            FilesTarget::Shared => &mut self.files,
            FilesTarget::Textures => &mut self.textures,
        }
    }

    /// Items/Storm kind whose source/selection relation
    /// jumps, editors and history act on: the current kind
    /// when it is one, else the last one shown.
    pub const fn item_kind(&self) -> BrowserKind {
        if self.browser.kind.is_item_kind() {
            self.browser.kind
        } else {
            self.browser.last_item_kind
        }
    }

    /// Item source as a mod index (None = base game). The
    /// stored pointed source is a `PageSource`; item kinds
    /// accept base/mod only (spec capabilities), so Custom
    /// cannot occur and `mod_index` is the pool key.
    pub fn item_source(&self) -> Option<usize> {
        self.browser.kinds[self.item_kind()]
            .list
            .pointed
            .mod_index()
    }

    pub fn set_item_source_for(&mut self, kind: BrowserKind, source: Option<usize>) {
        self.browser.kinds[kind].list.pointed = crate::pages::PageSource::from_mod_index(source);
    }

    pub fn set_item_source(&mut self, source: Option<usize>) {
        let kind = self.item_kind();
        self.set_item_source_for(kind, source);
    }

    pub fn item_type_filter(&self) -> Option<&'static modforge_core::model::ItemEntry> {
        match &self.browser.kinds[self.item_kind()].extra {
            KindExtra::Item { type_filter, .. } => *type_filter,
            _ => None,
        }
    }

    pub fn set_item_type_filter(
        &mut self,
        filter: Option<&'static modforge_core::model::ItemEntry>,
    ) {
        let kind = self.item_kind();
        if let KindExtra::Item { type_filter, .. } = &mut self.browser.kinds[kind].extra {
            *type_filter = filter;
        }
    }

    pub fn item_type_filter_mut(
        &mut self,
    ) -> &mut Option<&'static modforge_core::model::ItemEntry> {
        let kind = self.item_kind();
        let state = match kind {
            BrowserKind::Storm => &mut self.browser.kinds[BrowserKind::Storm],
            _ => &mut self.browser.kinds[BrowserKind::Items],
        };
        match &mut state.extra {
            KindExtra::Item { type_filter, .. } => Some(type_filter),
            _ => None,
        }
        .expect("item kind extra is Item")
    }

    pub fn selected_item(&self) -> Option<&ModItem> {
        match &self.browser.kinds[self.item_kind()].extra {
            KindExtra::Item { selected, .. } => selected.as_ref(),
            _ => None,
        }
    }

    pub fn take_selected_item(&mut self) -> Option<ModItem> {
        let kind = self.item_kind();
        match &mut self.browser.kinds[kind].extra {
            KindExtra::Item { selected, .. } => selected.take(),
            _ => None,
        }
    }

    pub fn set_selected_item_for(&mut self, kind: BrowserKind, item: Option<ModItem>) {
        let state = &mut self.browser.kinds[kind];
        match &item {
            Some(item) => {
                state.list.selection = Some(SelectionId::Item {
                    class: item.entry.class.to_owned(),
                    id: item.id.clone(),
                    path: item.path.to_string(),
                });
            }
            None => state.list.clear_selection(),
        }
        state.list.selected_index = None;
        if let KindExtra::Item { selected, .. } = &mut state.extra {
            *selected = item;
        }
    }

    pub fn set_selected_item(&mut self, item: Option<ModItem>) {
        let kind = self.item_kind();
        self.set_selected_item_for(kind, item);
    }

    /// Clear a deleted item's selection wherever it is held
    /// (Items and Storm keep separate selections).
    pub fn clear_item_selection_matching(&mut self, item: &ModItem) {
        for kind in [BrowserKind::Items, BrowserKind::Storm] {
            let state = &mut self.browser.kinds[kind];
            if let KindExtra::Item { selected, .. } = &mut state.extra
                && selected
                    .as_ref()
                    .is_some_and(|s| s.entry.class == item.entry.class && s.id == item.id)
            {
                *selected = None;
                state.list.clear_selection();
            }
        }
    }

    pub fn lang_source(&self) -> Option<usize> {
        self.browser.kinds[BrowserKind::Localization]
            .list
            .pointed
            .mod_index()
    }

    pub fn set_lang_source(&mut self, source: Option<usize>) {
        self.browser.kinds[BrowserKind::Localization].list.pointed =
            crate::pages::PageSource::from_mod_index(source);
    }

    pub fn lang_choice(&self) -> Language {
        match &self.browser.kinds[BrowserKind::Localization].extra {
            KindExtra::Lang { choice, .. } => *choice,
            _ => Language::ENGLISH,
        }
    }

    pub fn set_lang_choice(&mut self, choice: Language) {
        if let KindExtra::Lang { choice: slot, .. } =
            &mut self.browser.kinds[BrowserKind::Localization].extra
        {
            *slot = choice;
        }
    }

    pub fn lang_choice_mut(&mut self) -> &mut Language {
        match &mut self.browser.kinds[BrowserKind::Localization].extra {
            KindExtra::Lang { choice, .. } => Some(choice),
            _ => None,
        }
        .expect("Localization extra is Lang")
    }

    pub fn lang_type_filter_mut(&mut self) -> &mut LangTypeFilter {
        match &mut self.browser.kinds[BrowserKind::Localization].extra {
            KindExtra::Lang { type_filter, .. } => Some(type_filter),
            _ => None,
        }
        .expect("Localization extra is Lang")
    }

    pub fn lang_type_filter(&self) -> LangTypeFilter {
        match &self.browser.kinds[BrowserKind::Localization].extra {
            KindExtra::Lang { type_filter, .. } => *type_filter,
            _ => LangTypeFilter::All,
        }
    }

    pub fn lang_selected(&self) -> Option<&LangRow> {
        match &self.browser.kinds[BrowserKind::Localization].extra {
            KindExtra::Lang { selected, .. } => selected.as_ref(),
            _ => None,
        }
    }

    pub fn take_lang_selected(&mut self) -> Option<LangRow> {
        match &mut self.browser.kinds[BrowserKind::Localization].extra {
            KindExtra::Lang { selected, .. } => selected.take(),
            _ => None,
        }
    }

    pub fn set_lang_selected(&mut self, row: Option<LangRow>) {
        let state = &mut self.browser.kinds[BrowserKind::Localization];
        match &row {
            Some((key, _, _)) => {
                state.list.selection = Some(SelectionId::Lang { key: key.clone() });
            }
            None => state.list.clear_selection(),
        }
        state.list.selected_index = None;
        if let KindExtra::Lang { selected, .. } = &mut state.extra {
            *selected = row;
        }
    }

    pub fn scripts_tab(&self) -> crate::pages::ScriptsTab {
        match &self.browser.kinds[BrowserKind::Scripts].extra {
            KindExtra::Scripts { tab, .. } => *tab,
            _ => crate::pages::ScriptsTab::Scripts,
        }
    }

    pub fn set_scripts_tab(&mut self, tab: crate::pages::ScriptsTab) {
        if let KindExtra::Scripts { tab: slot, .. } =
            &mut self.browser.kinds[BrowserKind::Scripts].extra
        {
            *slot = tab;
        }
    }

    pub fn scripts_tab_mut(&mut self) -> &mut crate::pages::ScriptsTab {
        match &mut self.browser.kinds[BrowserKind::Scripts].extra {
            KindExtra::Scripts { tab, .. } => Some(tab),
            _ => None,
        }
        .expect("Scripts extra is Scripts")
    }

    pub fn scripts_source_chosen(&self) -> bool {
        match &self.browser.kinds[BrowserKind::Scripts].extra {
            KindExtra::Scripts { source_chosen, .. } => *source_chosen,
            _ => false,
        }
    }

    pub fn set_scripts_pointed(&mut self, source: crate::pages::PageSource) {
        let state = &mut self.browser.kinds[BrowserKind::Scripts];
        state.list.pointed = source;
        if let KindExtra::Scripts { source_chosen, .. } = &mut state.extra {
            *source_chosen = true;
        }
    }

    /// Scripts for the pointed source are loaded (derived:
    /// loaded source == pointed, no separate bool to drift).
    pub fn scripts_loaded(&self) -> bool {
        self.scripts.loaded_source.as_ref()
            == Some(&self.browser.kinds[BrowserKind::Scripts].list.pointed)
    }

    pub fn entity_index(&self) -> Option<usize> {
        match &self.browser.kinds[BrowserKind::Scripts].extra {
            KindExtra::Scripts { entity_index, .. } => *entity_index,
            _ => None,
        }
    }

    pub fn set_entity_selection(&mut self, index: Option<usize>) {
        let identity = index.and_then(|i| {
            self.scripts.entities.get(i).map(|e| SelectionId::Entity {
                inner: e.inner.clone(),
            })
        });
        if let KindExtra::Scripts {
            entity_selection,
            entity_index,
            ..
        } = &mut self.browser.kinds[BrowserKind::Scripts].extra
        {
            *entity_selection = identity;
            *entity_index = if entity_selection.is_some() {
                index
            } else {
                None
            };
        }
    }

    pub fn selected_index(&self, kind: BrowserKind) -> Option<usize> {
        self.browser.kinds[kind].list.selected_index
    }

    /// Select entry `index` of a file-backed kind's own
    /// list, storing its identity (not just the index).
    pub fn select_kind_entry(&mut self, kind: BrowserKind, index: usize) {
        let identity = match kind {
            BrowserKind::Audio => self
                .audio
                .entries
                .get(index)
                .map(|e| SelectionId::file(&e.inner, &e.source)),
            BrowserKind::Materials => self
                .materials
                .entries
                .get(index)
                .map(|e| SelectionId::file(&e.collected.inner, &e.collected.source)),
            BrowserKind::Adb => self
                .adb
                .entries
                .get(index)
                .map(|e| SelectionId::file(&e.collected.inner, &e.collected.source)),
            BrowserKind::Scripts => self
                .scripts
                .scripts
                .get(index)
                .map(|s| SelectionId::Script {
                    inner: s.inner.clone(),
                }),
            BrowserKind::Files => self
                .files
                .entries
                .get(index)
                .map(|e| SelectionId::file(&e.inner, &e.source)),
            BrowserKind::Textures => self
                .textures
                .entries
                .get(index)
                .map(|e| SelectionId::file(&e.inner, &e.source)),
            BrowserKind::Items | BrowserKind::Storm | BrowserKind::Localization => None,
        };
        if let Some(identity) = identity {
            self.browser.kinds[kind].list.set_selection(identity, index);
        }
    }

    pub fn clear_kind_selection(&mut self, kind: BrowserKind) {
        self.browser.kinds[kind].list.clear_selection();
    }

    /// Derived load state of a file index for a pointed
    /// source (Files/Textures bodies).
    pub fn index_load_state(
        &self,
        target: FilesTarget,
        pointed: &crate::pages::PageSource,
    ) -> LoadState {
        let state = self.files_state(target);
        LoadState::derive(
            pointed,
            state.loaded_source.as_ref(),
            state.load_gate.loading_source(),
        )
    }

    /// Derived load state of a kind's own list.
    pub fn kind_load_state(&self, kind: BrowserKind) -> LoadState {
        let pointed = &self.browser.kinds[kind].list.pointed;
        match kind {
            BrowserKind::Files => self.index_load_state(FilesTarget::Shared, pointed),
            BrowserKind::Textures => self.index_load_state(FilesTarget::Textures, pointed),
            BrowserKind::Audio => LoadState::derive(
                pointed,
                self.audio.loaded_source.as_ref(),
                self.audio.load_gate.loading_source(),
            ),
            BrowserKind::Materials => LoadState::derive(
                pointed,
                self.materials.loaded_source.as_ref(),
                self.materials.load_gate.loading_source(),
            ),
            BrowserKind::Adb => LoadState::derive(
                pointed,
                self.adb.loaded_source.as_ref(),
                self.adb.load_gate.loading_source(),
            ),
            BrowserKind::Scripts => LoadState::derive(
                pointed,
                self.scripts.loaded_source.as_ref(),
                self.scripts.load_gate.loading_source(),
            ),
            BrowserKind::Items | BrowserKind::Storm => {
                // A selectable mod's items arrive with the mod
                // scan; base-game items need the game-data load.
                let loaded = if pointed.mod_index().is_some() {
                    Some(pointed.clone())
                } else if self.forge.as_ref().is_some_and(|f| f.game_data_loaded) {
                    Some(crate::pages::PageSource::BaseGame)
                } else {
                    None
                };
                let loading = (self.game_gate.is_loading() && pointed.mod_index().is_none())
                    .then(|| pointed.clone());
                LoadState::derive(pointed, loaded.as_ref(), loading.as_ref())
            }
            BrowserKind::Localization => {
                let choice = self.lang_choice();
                let loaded = self.forge.as_ref().and_then(|forge| {
                    // A vanished mod index is not loaded; the
                    // base game's table must not claim it is.
                    let data = match pointed.mod_index() {
                        Some(i) => forge.mods.get(i)?,
                        None => &forge.game,
                    };
                    data.localizations
                        .contains_key(&choice)
                        .then(|| pointed.clone())
                });
                let loading = self
                    .lang_gate
                    .loading_source()
                    .filter(|lang| **lang == choice)
                    .map(|_| pointed.clone());
                LoadState::derive(pointed, loaded.as_ref(), loading.as_ref())
            }
        }
    }

    /// After a file index lands: re-resolve the list
    /// selection that reads from it by identity. Shared
    /// index = Files list; Textures index = Textures list
    /// only (independent indexes).
    pub fn reresolve_file_selections(&mut self, target: FilesTarget) {
        // Disjoint field borrows: the entry list and the
        // kind states are separate App fields, so resolving
        // in place clones nothing at base-game scale.
        let entries = match target {
            FilesTarget::Shared => &self.files.entries,
            FilesTarget::Textures => &self.textures.entries,
        };
        let kind = match target {
            FilesTarget::Shared => BrowserKind::Files,
            FilesTarget::Textures => BrowserKind::Textures,
        };
        self.browser.kinds[kind]
            .list
            .reresolve(entries, |selection, entry| {
                selection.matches_file(&entry.inner, &entry.source)
            });
    }

    /// Switch Browser kind. Each kind's state lives in
    /// `browser.kinds[kind]` and is rendered in place:
    /// switching changes only which state is shown (plus
    /// first-visit filter presets), never saves/restores or
    /// swaps anything, and loads nothing — Load buttons stay
    /// the deliberate trigger. Loaded data and dirty edits
    /// persist across switches.
    pub fn set_browser(&mut self, kind: BrowserKind) {
        if kind.is_item_kind() {
            self.browser.last_item_kind = kind;
        }
        if self.browser.kind == kind {
            return;
        }
        self.browser.kind = kind;
        if !self.browser.kinds[kind].visited {
            self.browser.kinds[kind].visited = true;
            // First visit only: preset the kind's own type
            // filter (Textures DDS); afterwards the user's
            // own filter text is what stays.
            if kind == BrowserKind::Textures {
                kind.spec()
                    .default_type_filter
                    .clone_into(&mut self.browser.kinds[kind].list.type_filter);
            }
            if kind == BrowserKind::Storm {
                self.set_item_type_filter(modforge_core::model::ItemEntry::by_class("Storm"));
            }
        }
        if kind.is_item_kind() {
            self.filter_cache = None;
            self.detail_cache = None;
        }
        self.record_nav();
    }

    fn nav_snapshot(&self) -> NavEntry {
        // Selection identity of the kind on screen (Browser
        // page only): list selection, or the entity
        // selection on the Scripts Entities tab.
        let (selection, source) = if self.page == Page::Browser {
            let kind = self.browser.kind;
            let state = &self.browser.kinds[kind];
            let selection = if kind == BrowserKind::Scripts
                && self.scripts_tab() == crate::pages::ScriptsTab::Entities
            {
                match &state.extra {
                    KindExtra::Scripts {
                        entity_selection, ..
                    } => entity_selection.clone(),
                    _ => None,
                }
            } else {
                state.list.selection.clone()
            };
            (selection, Some(state.list.pointed.clone()))
        } else {
            (None, None)
        };
        NavEntry {
            page: self.page,
            kind: self.browser.kind,
            scroll: self.page_scroll_offset,
            selection,
            source,
            item: self.selected_item().map(|item| ItemHistoryEntry {
                mod_id: self.item_source().and_then(|i| {
                    self.forge
                        .as_ref()
                        .and_then(|f| f.mods.get(i))
                        .map(|m| m.id.clone())
                }),
                class: item.entry.class.to_owned(),
                id: item.id.clone(),
            }),
        }
    }

    /// Record the current location in the unified history
    /// (truncating any forward entries, like a browser).
    pub fn record_nav(&mut self) {
        if self.nav_suppress {
            return;
        }
        let mut entry = self.nav_snapshot();
        if let Some(pos) = self.nav_history_pos {
            if self.nav_history.get(pos) == Some(&entry) {
                // Same location: keep its scroll current.
                if let Some(current) = self.nav_history.get_mut(pos) {
                    current.scroll = self.page_scroll_offset;
                }
                return;
            }
            // Leaving the current entry: remember where it
            // was scrolled to, for history back.
            if let Some(current) = self.nav_history.get_mut(pos) {
                current.scroll = self.page_scroll_offset;
            }
            let previous = self.nav_history.get(pos).cloned();
            self.nav_history.truncate(pos + 1);
            // A new page/kind starts at the top; selecting
            // another item in the same view keeps the place.
            let same_view = previous.is_some_and(|p| p.page == entry.page && p.kind == entry.kind);
            if !same_view {
                entry.scroll = 0.0;
                self.pending_scroll_restore = Some((0.0, 10));
            }
        }
        if self.nav_history.last() != Some(&entry) {
            self.nav_history.push(entry);
            if self.nav_history.len() > 10_000 {
                let excess = self.nav_history.len() - 10_000;
                self.nav_history.drain(..excess);
            }
        }
        self.nav_history_pos = Some(self.nav_history.len() - 1);
    }

    pub fn can_nav_back(&self) -> bool {
        self.nav_history_pos.is_some_and(|p| p > 0)
    }

    pub fn can_nav_forward(&self) -> bool {
        self.nav_history_pos
            .is_some_and(|p| p + 1 < self.nav_history.len())
    }

    /// Walk the unified history by `delta` (-1 back, +1
    /// forward) across all pages/kinds/items, dropping
    /// entries whose item is gone.
    pub fn navigate_history(&mut self, delta: isize) {
        let Some(current) = self.nav_history_pos else {
            return;
        };
        // Leaving this entry: remember its scroll place.
        if let Some(entry) = self.nav_history.get_mut(current) {
            entry.scroll = self.page_scroll_offset;
        }
        let mut pos = current as isize + delta;
        while pos >= 0 && (pos as usize) < self.nav_history.len() {
            let entry = self.nav_history[pos as usize].clone();
            // Resolve the item first: gone = drop entry and
            // keep walking; not loaded yet = stay put.
            let resolved = match &entry.item {
                None => Ok(None),
                Some(item) => self.resolve_history_entry(item).map(Some),
            };
            // Non-item selection identity: gone after its
            // kind loaded = drop entry and keep walking;
            // unloaded = land on the kind with the selection
            // pending for its Load button (no autoload, no
            // wrong-source namesake).
            let selection_identity = if entry.page == Page::Browser && !entry.kind.is_item_kind() {
                entry
                    .selection
                    .as_ref()
                    .map(crate::pages::browser::goto_identity_for_selection)
            } else {
                None
            };
            let selection_source = entry.source.clone();
            let selection_outcome = match (&selection_identity, &selection_source) {
                (Some(identity), Some(source)) => {
                    // Peek against the entry's source: the
                    // pointed selector moves there on landing.
                    let pointed = self.browser.kinds[entry.kind].list.pointed.clone();
                    self.browser.kinds[entry.kind].list.pointed = source.clone();
                    let outcome = self.goto_outcome(entry.kind, identity, source);
                    self.browser.kinds[entry.kind].list.pointed = pointed;
                    Some(outcome)
                }
                _ => None,
            };
            match resolved {
                Err(()) => return,
                Ok(None) if entry.item.is_some() => {
                    self.nav_history.remove(pos as usize);
                    if delta < 0 {
                        pos -= 1;
                    }
                }
                Ok(_)
                    if selection_outcome == Some(crate::pages::browser::GotoOutcome::NotFound) =>
                {
                    self.nav_history.remove(pos as usize);
                    if delta < 0 {
                        pos -= 1;
                    }
                }
                Ok(item) => {
                    self.nav_suppress = true;
                    self.page = entry.page;
                    self.set_browser(entry.kind);
                    if let Some(Some((source, item))) = item {
                        let kind = if entry.kind.is_item_kind() {
                            entry.kind
                        } else {
                            self.browser.last_item_kind
                        };
                        self.set_item_source_for(kind, source);
                        self.set_selected_item_for(kind, Some(item));
                    } else if let (Some(identity), Some(source)) =
                        (selection_identity, selection_source.clone())
                    {
                        self.browser.kinds[entry.kind].list.pointed = source.clone();
                        self.browser.pending_selection = Some(PendingSelection {
                            kind: entry.kind,
                            identity,
                            source,
                        });
                        self.apply_pending_selection();
                    } else if entry.page == Page::Browser
                        && !entry.kind.is_item_kind()
                        && let Some(source) = selection_source
                    {
                        // The recorded place had no row
                        // selected: restore that too, instead
                        // of leaving a later selection (or a
                        // gone row's stale index) in place.
                        self.browser.kinds[entry.kind].list.pointed = source;
                        self.clear_kind_selection(entry.kind);
                        match entry.kind {
                            BrowserKind::Localization => self.set_lang_selected(None),
                            BrowserKind::Scripts => self.set_entity_selection(None),
                            _ => {}
                        }
                    }
                    self.nav_suppress = false;
                    self.nav_history_pos = Some(pos as usize);
                    self.pending_scroll_restore = Some((entry.scroll, 10));
                    return;
                }
            }
        }
    }

    pub fn navigate_back(&mut self) {
        let dirty = self.editors_dirty();
        if dirty {
            let title = self.t("ui_unsaved_changes_title");
            let body = self.t("ui_discard_changes_confirm");
            let action = ConfirmAction::DiscardAndGo(self.source_page);
            self.confirm(title, body, action);
        } else if self.can_nav_back()
            && self
                .nav_history_pos
                .and_then(|pos| pos.checked_sub(1))
                .and_then(|pos| self.nav_history.get(pos))
                .is_some_and(|entry| entry.page == self.source_page)
        {
            // In-page Back to where history came from is a
            // history step: scroll place is restored.
            self.navigate_history(-1);
        } else {
            let target = self.source_page;
            self.navigate(target);
        }
    }

    /// Every dirty source, in one place. Quit guard
    /// (`has_unsaved`), recovery dump and discard clearing
    /// derive from this; add a source here and all three see
    /// it (recovery may still only list it by name when its
    /// content has no text form worth dumping).
    pub fn dirty_sources(&self) -> DirtySources {
        let mut out = DirtySources::default();
        out.set(DirtySource::Unexported, !self.unexported.is_empty());
        out.set(
            DirtySource::ItemEditor,
            self.item_editor.as_ref().is_some_and(|e| e.dirty),
        );
        out.set(
            DirtySource::LangEditor,
            self.lang_editor.as_ref().is_some_and(|e| e.dirty),
        );
        out.set(
            DirtySource::StormEditor,
            self.storm_editor.as_ref().is_some_and(|e| e.dirty),
        );
        out.set(DirtySource::Scripts, self.scripts.dirty);
        out.set(DirtySource::Materials, self.materials.dirty);
        out.set(DirtySource::Files, self.files.dirty());
        out.set(DirtySource::Textures, self.textures.dirty());
        out.set(DirtySource::Adb, self.adb.dirty);
        out.set(DirtySource::Config, self.config_dirty);
        out.set(DirtySource::ModForm, self.mod_form_dirty());
        out.set(DirtySource::Settings, self.settings_dirty());
        out
    }

    pub fn editors_dirty(&self) -> bool {
        self.dirty_sources().any_editor()
    }

    /// Discard exactly the modal-editor sources (the
    /// `DiscardAndGo` confirm): driven by the same table, so
    /// a fourth editor cannot be guarded but not cleared.
    /// Other sources keep their own success-only clearing in
    /// their load/save paths — clearing their flag here would
    /// mark un-saved content as saved.
    pub fn discard_editor_sources(&mut self) {
        for source in DirtySource::ALL.into_iter().filter(|s| s.is_editor()) {
            match source {
                DirtySource::ItemEditor => self.item_editor = None,
                DirtySource::LangEditor => self.lang_editor = None,
                DirtySource::StormEditor => self.storm_editor = None,
                _ => {}
            }
        }
    }

    /// Keep the shared recovery slot (dumped by the panic hook)
    /// in sync with dirty editors. Throttled to one rebuild per
    /// two seconds while dirty — building the snapshot clones
    /// editor text, which must not happen per frame. Clears the
    /// slot once everything is saved/discarded.
    pub fn refresh_recovery_snapshot(&mut self) {
        if self.dirty_sources().is_empty() {
            if self.recovery_registered {
                modforge_core::recovery::set_recovery_snapshot(None);
                self.recovery_registered = false;
                self.recovery_refreshed = None;
            }
            return;
        }
        let due = self
            .recovery_refreshed
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(2));
        if !due {
            return;
        }
        self.recovery_refreshed = Some(Instant::now());
        modforge_core::recovery::set_recovery_snapshot(Some(self.recovery_snapshot_text()));
        self.recovery_registered = true;
    }

    fn recovery_snapshot_text(&self) -> String {
        use crate::pages::EntryDoc as _;
        use std::fmt::Write as _;
        let dirty = self.dirty_sources();
        let mut out = String::new();
        // Header from the single table: every dirty source is
        // named even where no content section follows.
        let _ = writeln!(
            out,
            "dirty sources: {}",
            dirty
                .iter()
                .map(DirtySource::label)
                .collect::<Vec<_>>()
                .join(", ")
        );
        if let Some(editor) = &self.item_editor
            && editor.dirty
        {
            let _ = writeln!(
                out,
                "== item editor (target mod index: {:?}) ==\n{}\npath prefix draft: {}\n",
                editor.target_mod,
                editor.item.details(),
                editor.prefix_draft
            );
        }
        if let Some(editor) = &self.lang_editor
            && editor.dirty
        {
            let _ = writeln!(
                out,
                "== localization editor ({}) ==",
                editor.language.name()
            );
            for entry in &editor.entries {
                let _ = writeln!(out, "{} = {}", entry.key, entry.value);
            }
            out.push('\n');
        }
        if let Some(editor) = &self.storm_editor
            && editor.dirty
        {
            let _ = writeln!(
                out,
                "== STORM editor ({}) ==\n{}\n",
                editor.item.id,
                editor.storm().serialize()
            );
        }
        if self.scripts.dirty {
            let inner = self
                .selected_index(BrowserKind::Scripts)
                .and_then(|i| self.scripts.scripts.get(i))
                .map_or("<unknown script>", |s| s.inner.as_str());
            let _ = writeln!(
                out,
                "== Lua script ({inner}, mod: {}) ==\n{}\n",
                self.scripts.mod_id, self.scripts.text
            );
        }
        if self.config_dirty
            && let Some(doc) = &self.config_doc
        {
            let path = self
                .config_path
                .as_ref()
                .map_or_else(|| "<unknown cfg>".to_owned(), |p| p.display().to_string());
            let _ = writeln!(out, "== config ({path}) ==\n{doc}\n");
        }
        // Sources the old recovery dump omitted entirely.
        if dirty.contains(DirtySource::Unexported) {
            let mut ids: Vec<&str> = self.unexported.keys().map(String::as_str).collect();
            ids.sort_unstable();
            let _ = writeln!(out, "== unexported mods ==\n{}\n", ids.join(", "));
        }
        for (source, entries) in [
            (
                DirtySource::Materials,
                self.materials
                    .entries
                    .iter()
                    .filter(|e| e.cached_dirty)
                    .map(|e| {
                        (
                            e.collected.source.as_str(),
                            e.collected.inner.as_str(),
                            e.collected.serialize_doc(),
                        )
                    })
                    .collect::<Vec<_>>(),
            ),
            (
                DirtySource::Adb,
                self.adb
                    .entries
                    .iter()
                    .filter(|e| e.cached_dirty)
                    .map(|e| {
                        (
                            e.collected.source.as_str(),
                            e.collected.inner.as_str(),
                            e.collected.serialize_doc(),
                        )
                    })
                    .collect::<Vec<_>>(),
            ),
        ] {
            if dirty.contains(source) {
                let _ = writeln!(out, "== {} ==", source.label());
                if entries.is_empty() {
                    // Flag set without a dirty entry (defensive:
                    // refresh_dirty normally keeps them in sync).
                    let _ = writeln!(out, "(dirty flag set, no dirty entry recorded)");
                }
                for (src, inner, text) in entries {
                    let _ = writeln!(out, "-- {src}:{inner} --\n{text}");
                }
                out.push('\n');
            }
        }
        for (source, state) in [
            (DirtySource::Files, &self.files),
            (DirtySource::Textures, &self.textures),
        ] {
            if dirty.contains(source)
                && let Some(fingerprint) = state.dirty_fingerprint()
            {
                let entry = state
                    .detail_entry
                    .as_ref()
                    .map_or("<unknown file>", |e| e.inner.as_str());
                let _ = writeln!(
                    out,
                    "== {} ({entry}) ==\n{}\n",
                    source.label(),
                    fingerprint
                        .strip_prefix("detail:\0")
                        .unwrap_or(&fingerprint)
                );
            }
        }
        if dirty.contains(DirtySource::ModForm) {
            let f = &self.mod_form;
            let _ = writeln!(
                out,
                "== mod form ==\nid={} name={} author={} version={} created={} modifies_level={} supported={:?}\n{}\n",
                f.id, f.name, f.author, f.version, f.created_on, f.modifies_level, f.supported,
                f.description
            );
        }
        if dirty.contains(DirtySource::Settings) {
            let _ = writeln!(out, "== settings ==\n{}\n", self.settings.to_json());
        }
        out
    }

    /// Park `pending` and ask before discarding the dirty state
    /// it would overwrite. Confirm runs it (see `run_confirm`);
    /// cancelling the modal clears it.
    pub fn confirm_discard(&mut self, pending: PendingDiscard) {
        self.pending_discard = Some(pending);
        let title = self.t("ui_unsaved_changes_title");
        let body = self.t("ui_discard_changes_confirm");
        self.confirm(title, body, ConfirmAction::DiscardPending);
    }

    pub fn has_unsaved(&self) -> bool {
        !self.dirty_sources().is_empty()
    }

    /// Drop state parked behind a modal (discard target, page
    /// source, overwrite write) when that modal is cancelled —
    /// otherwise a later unrelated confirm runs the stale action.
    pub fn clear_parked_pending(&mut self) {
        self.pending_discard = None;
        for (_, state) in self.browser.kinds.iter_mut() {
            state.list.pending_source = None;
        }
        self.files.pending_write = None;
        self.textures.pending_write = None;
        self.adb.pending_write = None;
        self.audio.pending_write = None;
    }

    /// Drop every cached preview/detail derived from data
    /// that may have just been edited or overwritten, so no
    /// pane keeps showing the pre-edit version: item detail
    /// plus relations, lang rows and icons (generation-keyed),
    /// DDS preview and audio waveform/probe. Call after any
    /// save/overwrite; cheap (caches rebuild lazily).
    pub fn invalidate_previews(&mut self) {
        self.items_generation = self.items_generation.wrapping_add(1);
        self.detail_cache = None;
        self.relation_cache = None;
        self.lang_cache = None;
        self.lang_filtered = None;
        self.icon_cache.clear();
        self.browser.texture_preview = None;
        self.browser.texture_pending = None;
        self.audio.waveform = None;
        self.audio.probe = None;
        // Raw detail of a file edited in its typed editor
        // (or overwritten) must re-read, not show the
        // pre-edit XML. Dirty raw edits are the user's
        // current version — never drop those.
        if !self.files.dirty() {
            self.files.detail = None;
        }
        if !self.textures.dirty() {
            self.textures.detail = None;
        }
    }

    pub fn mark_unexported(&mut self, mod_index: usize) {
        self.invalidate_previews();
        if let Some(id) = self
            .forge
            .as_ref()
            .and_then(|f| f.mods.get(mod_index))
            .map(|m| m.id.clone())
        {
            self.unexported_generation = self.unexported_generation.wrapping_add(1);
            self.unexported.insert(id, self.unexported_generation);
        }
    }

    /// Generation stamp of a mod's unexported edits at export
    /// start (`None` = clean then).
    pub fn unexported_snapshot(&self, mod_id: &str) -> Option<u64> {
        self.unexported.get(mod_id).copied()
    }

    /// Clear a mod's unexported flag after a successful
    /// export, unless an edit landed during it (generation
    /// moved): those edits were not in the exported snapshot
    /// and must stay marked. Returns true when cleared.
    pub fn clear_unexported_if_unchanged(&mut self, mod_id: &str, snapshot: Option<u64>) -> bool {
        if self.unexported_snapshot(mod_id) == snapshot {
            self.unexported.remove(mod_id);
            true
        } else {
            false
        }
    }

    pub(crate) fn mod_ids(&self) -> Vec<String> {
        self.forge
            .as_ref()
            .map(|f| f.mods.iter().map(|m| m.id.clone()).collect())
            .unwrap_or_default()
    }

    /// After the mod list is rebuilt (scan/reload), remap every stored
    /// index by mod id so state can't silently point at a different mod.
    // Index audit (Tier 6): every stored mod index goes
    // through here — edit/clone/source/loaded/pending per
    // kind, editors, modals, pending discard, saved Browser
    // states. Generation-keyed caches (filter/bundle/lang/
    // detail/relation) are safe because callers bump
    // `items_generation` + clear `icon_cache` before remap.
    // Merge-plan indices are into the selected-mods slice and
    // invalidated by id-set change; loadouts/unexported/nav
    // are by id; entry selections (files/scripts/materials/
    // adb/audio/config/storm rules) are not mod indices and
    // are cleared/recomputed on their own loads. Worker
    // results that land later carry mod ids and verify the
    // target before any success toast (IconReplaced).
    pub fn remap_after_rescan(&mut self, old_ids: &[String]) {
        let new_ids = self.mod_ids();
        let remap = |idx: Option<usize>| -> Option<usize> {
            let id = old_ids.get(idx?)?;
            new_ids.iter().position(|n| n == id)
        };
        self.edit_mod = remap(self.edit_mod);
        for clone_mod in [
            &mut self.files.clone_mod,
            &mut self.textures.clone_mod,
            &mut self.adb.clone_mod,
            &mut self.audio.clone_mod,
        ] {
            *clone_mod = remap(*clone_mod);
        }
        // Every kind's pointed/pending source remaps by
        // mod id. A vanished mod
        // falls back to base game and clears that list's
        // selection (identity included) instead of pointing
        // at whichever mod took the index; a remapped index
        // for the same mod keeps the selection.
        for (_, state) in self.browser.kinds.iter_mut() {
            let list = &mut state.list;
            let before = list.pointed.clone();
            let taken = std::mem::take(&mut list.pointed);
            list.pointed = taken.remapped(remap);
            let list_vanished = matches!(before, crate::pages::PageSource::Mod(_))
                && list.pointed == crate::pages::PageSource::BaseGame;
            if list_vanished {
                list.clear_selection();
            }
            list.pending_source = list.pending_source.take().map(|s| s.remapped(remap));
            // Snapshots follow their list selection: a
            // vanished mod's item/lang/entity selection goes
            // with it, never onto a namesake.
            if list_vanished {
                match &mut state.extra {
                    KindExtra::Item { selected, .. } => *selected = None,
                    KindExtra::Lang { selected, .. } => *selected = None,
                    KindExtra::Scripts {
                        entity_selection,
                        entity_index,
                        ..
                    } => {
                        *entity_selection = None;
                        *entity_index = None;
                    }
                    KindExtra::None => {}
                }
            }
        }
        self.scripts.loaded_source = self.scripts.loaded_source.take().map(|s| s.remapped(remap));
        self.scripts.load_gate.remap(|s| s.remapped(remap));
        self.scripts.entities_gate.remap(|s| s.remapped(remap));
        for gate in [
            &mut self.materials.load_gate,
            &mut self.files.load_gate,
            &mut self.textures.load_gate,
            &mut self.adb.load_gate,
            &mut self.audio.load_gate,
        ] {
            gate.remap(|s| s.remapped(remap));
        }
        for loaded in [
            &mut self.materials.loaded_source,
            &mut self.files.loaded_source,
            &mut self.textures.loaded_source,
            &mut self.adb.loaded_source,
            &mut self.audio.loaded_source,
        ] {
            *loaded = loaded.take().map(|s| s.remapped(remap));
        }
        if let Some(e) = &mut self.item_editor {
            e.source = remap(e.source);
            e.target_mod = remap(e.target_mod);
        }
        if let Some(e) = &mut self.lang_editor {
            e.target_mod = remap(e.target_mod);
        }
        if let Some(e) = &mut self.storm_editor {
            e.target_mod = remap(e.target_mod);
        }
        // Every modal carrying a mod index remaps; a vanished
        // target closes the modal (plain usize, no None state)
        // instead of acting on whichever mod took its place.
        let modal_index = match &mut self.modal {
            Some(
                Modal::Confirm {
                    action:
                        ConfirmAction::DeleteMod(i)
                        | ConfirmAction::ExportAnyway { index: i, .. }
                        | ConfirmAction::ExportAsAnyway { index: i, .. }
                        | ConfirmAction::DeleteItem { mod_index: i, .. },
                    ..
                }
                | Modal::AddToMod { selected: i, .. }
                | Modal::AddBundleToMod { selected: i, .. }
                | Modal::ExportCheck { mod_index: i, .. }
                | Modal::ExportPreview { mod_index: i, .. }
                | Modal::ExportAsPreview { mod_index: i, .. },
            ) => Some(i),
            _ => None,
        };
        if let Some(i) = modal_index {
            match remap(Some(*i)) {
                Some(n) => *i = n,
                None => self.modal = None,
            }
        }
        match &mut self.pending_discard {
            Some(PendingDiscard::OpenModEdit(i)) => match remap(Some(*i)) {
                Some(n) => *i = n,
                None => self.pending_discard = None,
            },
            Some(PendingDiscard::OpenItemEditor(_, source)) => {
                *source = remap(*source);
            }
            _ => {}
        }
        // History entries, the pending goto selection and
        // the row-raw resolution carry pointed sources too:
        // remap by mod id; a vanished mod clears the
        // pending/row-raw state instead of landing on
        // whichever mod took the index (history selection
        // drops with its entry on restore).
        for entry in &mut self.nav_history {
            if let Some(source) = entry.source.take() {
                let vanished = matches!(source, crate::pages::PageSource::Mod(_));
                let remapped = source.remapped(remap);
                if vanished && remapped == crate::pages::PageSource::BaseGame {
                    entry.selection = None;
                    entry.source = None;
                } else {
                    entry.source = Some(remapped);
                }
            }
        }
        if let Some(pending) = &mut self.browser.pending_selection {
            let vanished = matches!(pending.source, crate::pages::PageSource::Mod(_));
            pending.source = pending.source.clone().remapped(remap);
            if vanished && pending.source == crate::pages::PageSource::BaseGame {
                self.browser.pending_selection = None;
            }
        }
        if let Some(state) = &mut self.browser.row_raw {
            let source = match &mut state.key {
                RowRawKey::Item { source, .. } | RowRawKey::Lang { source, .. } => source,
            };
            if source.is_some() {
                *source = remap(*source);
                if source.is_none() {
                    // The row's mod vanished: the resolution
                    // must not re-point at the base game.
                    self.browser.row_raw = None;
                }
            }
        }
    }

    /// Rescan the Mods folder on a worker (was a main-thread
    /// scan freezing the UI); result swaps in via
    /// `JobMsg::ModsLoaded`, remapping stored mod indices.
    /// Returns false when another job is busy.
    pub fn rescan_mods(&mut self) -> bool {
        self.rescan_mods_announcing(false)
    }

    pub fn rescan_mods_announcing(&mut self, announce: bool) -> bool {
        let Some(config) = self.forge.as_ref().map(|f| f.user_config.clone()) else {
            return false;
        };
        if config.game_dir.trim().is_empty() {
            return false;
        }
        let old = self.mod_ids();
        let game_dir = config.game_dir.clone();
        crate::jobs::spawn_gated!(self, self.mods_gate, game_dir, |token, tx| {
            let mods = Forge::scan_mods_snapshot(&config);
            let _ = tx.send(JobMsg::ModsLoaded(token, mods, old, announce));
        })
    }

    /// Load base-game data on a worker and swap it into the
    /// live forge (Items Load button): UI stays usable, only
    /// the sidebar spinner shows. Returns false when busy.
    pub fn load_game_data_async(&mut self) -> bool {
        let Some(config) = self.forge.as_ref().map(|f| f.user_config.clone()) else {
            return false;
        };
        if config.game_dir.trim().is_empty() {
            return false;
        }
        let game_dir = config.game_dir.clone();
        crate::jobs::spawn_gated!(self, self.game_gate, game_dir, |token, tx| {
            let data = Forge::load_game_data_snapshot(&config);
            let _ = tx.send(JobMsg::GameDataLoaded(token, Box::new(data), true));
        })
    }

    // ── Unified navigation history ──────────────────────────────────────
    // Session-only log of every page/kind/item visited this
    // run. Cleared on app close and never persisted; entries
    // whose item is gone are dropped while walking. Sidebar
    // arrows, mouse side buttons and Alt+arrows walk it.

    /// Select an item and record it in the history log
    /// (consecutive duplicates collapse). List clicks use
    /// this; jumps go through the `goto` funnel, which sets
    /// the row's own source with the selection.
    pub fn select_item(&mut self, item: ModItem) {
        self.set_selected_item(Some(item));
        self.record_nav();
    }

    /// `Ok(Some)` = resolved, `Ok(None)` = mod/item gone (drop the
    /// entry), `Err` = data not loaded yet (keep, don't navigate).
    fn resolve_history_entry(
        &self,
        entry: &ItemHistoryEntry,
    ) -> Result<Option<(Option<usize>, ModItem)>, ()> {
        let forge = self.forge.as_ref().ok_or(())?;
        let (source, data) = match &entry.mod_id {
            None => (None, &forge.game),
            Some(mod_id) => match forge.mods.iter().position(|m| &m.id == mod_id) {
                Some(idx) => (Some(idx), &forge.mods[idx]),
                None => return Ok(None),
            },
        };
        if data.items.is_empty() {
            return Err(());
        }
        Ok(data
            .items
            .iter()
            .find(|i| i.entry.class == entry.class && i.id == entry.id)
            .map(|i| (source, i.clone())))
    }

    fn on_forge_ready(&mut self, forge: Forge, ctx: &egui::Context) {
        self.items_generation = self.items_generation.wrapping_add(1);
        self.icon_cache.clear();
        self.set_lang_choice(forge.user_config.language);
        self.settings = forge.user_config.clone();
        let dir = &forge.config_dir;
        self.kcd = KcdPrefs::load(&dir.join("kcd-converter.properties"));
        self.loadouts = Loadouts::load(&dir.join("loadouts.properties"));
        self.conflict_prefs = ConflictPrefs::load(&dir.join("conflict-checker.properties"));
        self.ensure_ui_language(forge.user_config.language);
        self.conflict_text = self.ui.as_ref().map_or_else(String::new, |ui| {
            ui.get(forge.user_config.language, "ui_conflicts_hint", &[])
        });
        self.recent = modforge_core::mods::RecentMods::load(&dir.join("recent-mods.properties"));
        let state = dir.join("update-check.properties");
        // History is session-only: start empty, and remove
        // the legacy persisted file from older versions.
        self.nav_history.clear();
        self.nav_history_pos = None;
        let _ = std::fs::remove_file(dir.join("item-history.txt"));
        self.forge = Some(forge);
        self.record_nav();
        if !self.startup_autoload_done {
            self.startup_autoload_done = true;
            self.autoload_startup_pages();
        }
        // update check in background
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            run_job_catching(
                &tx,
                "Update check".to_owned(),
                false,
                JobRecovery::None,
                move |tx| {
                    if let Some(release) = modforge_core::update::check(
                        &state,
                        modforge_core::update::app_version(),
                        &modforge_core::update::fetch_latest,
                    ) {
                        let _ = tx.send(JobMsg::UpdateAvailable(release));
                    }
                },
            );
            ctx.request_repaint();
        });
    }

    fn refresh_conflict_report(&mut self, scan: &ScanResult) {
        let report = ConflictReport::from_scan(scan, &self.conflict_prefs.whitelist);
        self.conflict_text = modforge_core::conflicts::report_now(&report);
        self.conflict_report = Some(report);
        self.conflict_report_gen = self.conflict_report_gen.wrapping_add(1);
    }

    /// Show a job's report as a message modal; never clobber
    /// an open confirm — toast instead.
    fn show_message_modal(&mut self, title: String, body: String) {
        if self.modal.is_some() {
            self.success(format!("{title}: {body}"));
        } else {
            self.modal = Some(Modal::Message { title, body });
        }
    }

    fn poll_jobs(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            // Busy clears on JobDone/Failed, not on the first
            // result message: combined jobs send several.
            match msg {
                JobMsg::ForgeReady(forge) => self.on_forge_ready(*forge, ctx),
                JobMsg::SystemFonts(fonts) => install_fonts(ctx, fonts),
                JobMsg::GameDataLoaded(token, data, announce) => {
                    // Stale (unloaded / superseded while loading):
                    // drop without resurrecting or toasting.
                    if self.game_gate.accept(&token) {
                        self.apply_game_data_loaded(*data);
                        if announce {
                            self.success_key("ui_refresh_success", &[]);
                        }
                    }
                }
                JobMsg::FileWritten(Ok(msg)) => self.success(msg),
                JobMsg::FileWritten(Err(msg)) => self.error(msg),
                JobMsg::RelationCacheLoaded(generation, source, pool, index) => {
                    if self.relation_pending == Some((generation, source)) {
                        self.relation_pending = None;
                    }
                    // Stale (data changed / source switched
                    // since spawn): drop, next detail rebuilds.
                    if generation == self.items_generation && source == self.item_source() {
                        self.relation_cache = Some(crate::pages::RelationCache {
                            generation,
                            source,
                            pool,
                            index,
                        });
                        self.detail_cache = None;
                        self.bundle_cache = None;
                        self.direct_bundle_cache = None;
                    }
                }
                JobMsg::ModsLoaded(token, mods, old, announce) => {
                    if !self.mods_gate.accept(&token) {
                        continue;
                    }
                    self.apply_mods_loaded(mods, &old);
                    if announce {
                        let n = self.forge.as_ref().map_or(0, |f| f.mods.len());
                        self.info_key("ui_mods_loaded_count", &[&n.to_string()]);
                    }
                }
                JobMsg::ReloadedAll(game_token, mods_token, data, mods, old) => {
                    // Each half gated separately: unloading game
                    // data mid-reload drops only that half.
                    let game_current = self.game_gate.accept(&game_token);
                    let mods_current = self.mods_gate.accept(&mods_token);
                    if game_current {
                        self.apply_game_data_loaded(*data);
                    }
                    if mods_current {
                        self.apply_mods_loaded(mods, &old);
                    }
                    if game_current || mods_current {
                        if let Some(forge) = &self.forge {
                            self.set_lang_choice(forge.user_config.language);
                        }
                        self.success_key("ui_refresh_success", &[]);
                    }
                }
                JobMsg::LanguageLoaded(token, map) => {
                    let current = self.lang_gate.accept(&token);
                    if let Some(map) = map {
                        // Keyed by language, so even a stale
                        // landing inserts correct data; only the
                        // warning is gated on currency.
                        if let Some(forge) = &mut self.forge {
                            forge.game.localizations.insert(token.source, map);
                        }
                        self.lang_cache = None;
                        self.lang_filtered = None;
                    } else if current {
                        let name = token.source.display_name();
                        self.warn(self.tf("ui_no_localization_data", &[name]));
                    }
                }
                JobMsg::ScriptsLoaded(payload) => self.apply_scripts_loaded(*payload),
                JobMsg::EntitiesLoaded(token, entities) => {
                    // Drop stale results: a reload/unload since
                    // the collect started wins (token), and the
                    // entities must still belong to the loaded
                    // source.
                    if self.scripts.entities_gate.accept(&token)
                        && self.scripts.loaded_source == Some(token.source)
                    {
                        self.scripts.entities = entities;
                        self.scripts.entities_filtered_cache = None;
                        self.scripts.entities_loaded = true;
                        // Selection by identity survives reload.
                        let entities = &self.scripts.entities;
                        if let KindExtra::Scripts {
                            entity_selection,
                            entity_index,
                            ..
                        } = &mut self.browser.kinds[BrowserKind::Scripts].extra
                        {
                            let found = entity_selection.as_ref().and_then(|sel| {
                                entities.iter().position(|e| {
                                    matches!(sel, SelectionId::Entity { inner } if inner == &e.inner)
                                })
                            });
                            *entity_index = found;
                            if found.is_none() {
                                *entity_selection = None;
                            }
                        }
                    }
                }
                JobMsg::JobDone => {
                    self.busy = None;
                }
                JobMsg::LatestGameVersion(version) => {
                    // Prefill only: never overwrite what the
                    // user already typed while it fetched.
                    if self.version_check_input.trim().is_empty()
                        && let Some(version) = version
                    {
                        self.version_check_input = version;
                    }
                }
                JobMsg::UpdateAvailable(release) => {
                    // don't clobber a pending confirmation
                    if self.modal.is_none() {
                        self.modal = Some(Modal::UpdateAvailable(release));
                    }
                }
                JobMsg::ModTrashed { id, result } => match result {
                    Ok(target) => {
                        if let Some(target) = target {
                            self.success_key(
                                "ui_mod_trashed",
                                &[&id, &target.display().to_string()],
                            );
                        }
                        // Removing a mod shifts every stored
                        // index after it: remap by id exactly
                        // like a rescan (was: indices silently
                        // pointed at different mods, caches
                        // kept serving the trashed mod's data).
                        let old_ids = self.mod_ids();
                        if let Some(forge) = &mut self.forge {
                            forge.mods.retain(|m| m.id != id);
                        }
                        self.unexported.remove(&id);
                        self.invalidate_previews();
                        self.remap_after_rescan(&old_ids);
                        self.navigate(Page::Mods);
                    }
                    Err(e) => self.error_key("ui_delete_failed", &[&e.to_string()]),
                },
                JobMsg::ModRestored(result) => match result {
                    Ok(target) => {
                        let name = target
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        self.success_key("ui_mod_restored", &[&name]);
                        self.pending_rescan_mods = true;
                    }
                    Err(e) => self.error_key("ui_mod_restore_failed", &[&e.to_string()]),
                },
                JobMsg::Installed(placed, errors) => {
                    for name in &placed {
                        self.success_key("ui_mod_installed", &[name]);
                    }
                    for e in &errors {
                        self.error_key("ui_mod_install_failed", &[e]);
                    }
                    if !placed.is_empty() {
                        self.pending_rescan_mods = true;
                    }
                }
                JobMsg::Exported(name, snapshot, outcome) => {
                    let bumped = match outcome {
                        Ok(done) => {
                            if !self.clear_unexported_if_unchanged(&name, snapshot) {
                                self.warn(format!(
                                    "{name} exported, but edits made during the export are not exported yet"
                                ));
                            }
                            self.success_key("ui_mod_exported", &[&name]);
                            if let Some(warning) = done.backup_warning {
                                self.warn(warning);
                            }
                            for warning in done.warnings.iter().take(10) {
                                self.warn(warning.clone());
                            }
                            if done.warnings.len() > 10 {
                                self.warn(format!(
                                    "…and {} more export warnings",
                                    done.warnings.len() - 10
                                ));
                            }
                            for warning in done.lossy_warnings.iter().take(5) {
                                self.warn(warning.clone());
                            }
                            if done.lossy_warnings.len() > 5 {
                                self.warn(format!(
                                    "…and {} more regenerated entr{} with lossy shapes dropped (listed in the export preview)",
                                    done.lossy_warnings.len() - 5,
                                    if done.lossy_warnings.len() == 6 { "y" } else { "ies" }
                                ));
                            }
                            done.bumped_version
                        }
                        Err(error) => {
                            self.error(error.to_string());
                            None
                        }
                    };
                    if let Some(version) = bumped {
                        self.info_key("ui_version_bumped", &[&version]);
                        // Sync the form only when it edits this
                        // mod and its version was not changed
                        // during the export (it still equals the
                        // slot's pre-bump version).
                        let form_is_this_mod = self.edit_mod.is_some_and(|i| {
                            self.forge
                                .as_ref()
                                .and_then(|f| f.mods.get(i))
                                .is_some_and(|m| m.id == name)
                        });
                        if let Some(m) = self
                            .forge
                            .as_mut()
                            .and_then(|f| f.mods.iter_mut().find(|m| m.id == name))
                        {
                            if form_is_this_mod && self.mod_form.version == m.mod_version {
                                self.mod_form.version.clone_from(&version);
                            }
                            m.mod_version = version;
                        }
                    }
                }
                JobMsg::ExportedAs(name, dest, outcome) => match outcome {
                    Ok(done) => {
                        self.success(format!("{name} exported as {}", dest.display()));
                        if let Some(warning) = done.backup_warning {
                            self.warn(warning);
                        }
                        for warning in done
                            .warnings
                            .iter()
                            .chain(done.lossy_warnings.iter())
                            .take(10)
                        {
                            self.warn(warning.clone());
                        }
                        let total = done.warnings.len() + done.lossy_warnings.len();
                        if total > 10 {
                            self.warn(format!(
                                "…and {} more export-as warnings (see preview)",
                                total - 10
                            ));
                        }
                    }
                    Err(error) => self.error(error.to_string()),
                },
                JobMsg::ConflictScan(scan) => {
                    self.refresh_conflict_report(&scan);
                    if !scan.warnings.is_empty() {
                        let _ = write!(
                            self.conflict_text,
                            "\n{}\n{}",
                            self.t("ui_conflicts_warnings"),
                            scan.warnings.join("\n")
                        );
                    }
                    self.conflict_scan = Some(*scan);
                }
                JobMsg::ArchiveDone(result) => {
                    let (title, body) = match result {
                        Ok(text) => (self.t("ui_archive_done_title"), text),
                        Err(e) => (self.t("ui_archive_error_title"), e.to_string()),
                    };
                    self.show_message_modal(title, body);
                }
                JobMsg::ModCheckDone(title, body) => {
                    self.show_message_modal(title, body);
                }
                JobMsg::MergePlanDone(result) => match result {
                    Ok(plan) => {
                        self.merge.choices.clear();
                        self.merge.pak_offsets = None;
                        self.merge.pak_unresolved = None;
                        self.merge.plan = Some(*plan);
                    }
                    Err(e) => self.error_core(&e),
                },
                JobMsg::MergeDone(dest, result) => match result {
                    Ok(report) => {
                        // Fresh pak-merge state: the plan was
                        // consumed by the job, and stale
                        // sources/picks must not linger as a
                        // half-visible merge. Output path stays
                        // for convenience.
                        self.merge.sources.clear();
                        self.merge.plan = None;
                        self.merge.choices.clear();
                        self.merge.pak_offsets = None;
                        self.merge.pak_unresolved = None;
                        self.success(format!(
                            "Merged {} entries ({} conflicts resolved) into {}",
                            report.entries,
                            report.conflicts_resolved,
                            dest.display()
                        ));
                    }
                    Err(e) => {
                        // Plan was consumed; picks without a plan
                        // are stale. Sources/output stay so the
                        // user can Analyze and retry.
                        self.merge.plan = None;
                        self.merge.choices.clear();
                        self.merge.pak_offsets = None;
                        self.merge.pak_unresolved = None;
                        self.error_core(&e);
                    }
                },
                JobMsg::MergeSourcesFound(files) => self.merge_add_sources(files),
                JobMsg::AudioLoaded(token, label, entries, skipped) => {
                    if !self.audio.load_gate.accept(&token) {
                        continue;
                    }
                    let source = token.source;
                    if skipped > 0 {
                        self.warn(format!(
                            "{skipped} pak(s) unreadable and skipped in the audio collect."
                        ));
                    }
                    let had_selection = self.browser.kinds[BrowserKind::Audio]
                        .list
                        .selection
                        .is_some();
                    self.audio.entries = entries;
                    let entries = &self.audio.entries;
                    let kept = self.browser.kinds[BrowserKind::Audio]
                        .list
                        .reresolve(entries, |sel, e| sel.matches_file(&e.inner, &e.source));
                    if !had_selection && !kept && !self.audio.entries.is_empty() {
                        self.select_kind_entry(BrowserKind::Audio, 0);
                    }
                    self.audio.filter_cache = None;
                    self.audio.source_label = label;
                    self.audio.loaded_source = Some(source);
                }
                JobMsg::AudioWaveform(location, peaks, duration) => {
                    if self.audio.waveform_pending.as_deref() == Some(location.as_str()) {
                        self.audio.waveform_pending = None;
                        // Decoded duration fills in where the
                        // decoder reports none (Vorbis).
                        if duration.is_some() {
                            if self.audio.playing.as_deref() == Some(location.as_str())
                                && self.audio.duration.is_none()
                            {
                                self.audio.duration = duration;
                            }
                            if self
                                .audio
                                .probe
                                .as_ref()
                                .is_none_or(|(loc, probed)| *loc != location || probed.is_none())
                                && self
                                    .selected_index(BrowserKind::Audio)
                                    .and_then(|i| self.audio.entries.get(i))
                                    .is_some_and(|e| e.location_eq(&location))
                            {
                                self.audio.probe = Some((location.clone(), duration));
                            }
                        }
                        self.audio.waveform = Some((location, peaks, duration));
                    }
                }
                JobMsg::FileDetailLoaded(target, location, detail) => {
                    let state = self.files_state_mut(target);
                    if state.detail_pending.as_deref() == Some(location.as_str()) {
                        state.detail_pending = None;
                        state.detail = Some(*detail);
                    }
                }
                JobMsg::RowRawResolved(key, containing) => {
                    if let Some(state) = &mut self.browser.row_raw
                        && state.key == key
                    {
                        state.resolution = match containing {
                            modforge_core::row_anchor::ContainingFile::Found(entry) => {
                                RowRawResolution::Found(*entry)
                            }
                            modforge_core::row_anchor::ContainingFile::NotOnDisk(msg)
                            | modforge_core::row_anchor::ContainingFile::RowNotInFile(msg) => {
                                RowRawResolution::Missing(msg)
                            }
                        };
                        state.anchor_path = None;
                        state.check = None;
                        state.scroll_pending = true;
                    }
                }
                JobMsg::TexturePreviewLoaded(location, result) => {
                    if self.browser.texture_pending.as_deref() == Some(location.as_str()) {
                        self.browser.texture_pending = None;
                        self.browser.texture_preview = Some(match result {
                            Ok((rgba, note)) => {
                                let image = egui::ColorImage::from_rgba_unmultiplied(
                                    [rgba.width as usize, rgba.height as usize],
                                    &rgba.pixels,
                                );
                                TexturePreview {
                                    handle: Some(ctx.load_texture(
                                        format!("browser-tex-{location}"),
                                        image,
                                        egui::TextureOptions::LINEAR,
                                    )),
                                    width: rgba.width,
                                    height: rgba.height,
                                    location,
                                    note,
                                }
                            }
                            Err(note) => TexturePreview {
                                location,
                                handle: None,
                                width: 0,
                                height: 0,
                                note,
                            },
                        });
                    }
                }
                JobMsg::MaterialsLoaded(token, label, entries, skipped, discard) => {
                    if !self.materials.load_gate.accept(&token) {
                        continue;
                    }
                    let source = token.source;
                    // Edits made while loading win over the
                    // landing result (typed or raw),
                    // unless they are exactly the dirty state
                    // the user confirmed discarding at spawn.
                    let dirty = self.materials.dirty || self.files.dirty();
                    let confirmed = discard.is_some()
                        && discard == self.materials.dirty_fingerprint(&self.files);
                    if dirty && !confirmed {
                        self.warn(
                            "Materials load finished, but unsaved edits made meanwhile were kept — load again to discard them"
                                .to_owned(),
                        );
                    } else {
                        if skipped > 0 {
                            self.warn(format!(
                                "{skipped} material source(s) unreadable/unparseable and skipped."
                            ));
                        }
                        let had_selection = self.browser.kinds[BrowserKind::Materials]
                            .list
                            .selection
                            .is_some();
                        self.materials.entries = entries;
                        let entries = &self.materials.entries;
                        let kept = self.browser.kinds[BrowserKind::Materials]
                            .list
                            .reresolve(entries, |sel, e| {
                                sel.matches_file(&e.collected.inner, &e.collected.source)
                            });
                        if !kept {
                            self.materials.material_index = 0;
                            if !had_selection && !self.materials.entries.is_empty() {
                                self.select_kind_entry(BrowserKind::Materials, 0);
                            }
                        }
                        self.materials.filter_cache = None;
                        self.materials.source_label = label;
                        self.materials.loaded_source = Some(source);
                        self.materials.dirty = false;
                        if self.files.dirty() {
                            // The confirmed-discarded raw
                            // detail goes with the old entries.
                            self.files.detail = None;
                            self.files.detail_entry = None;
                            self.files.detail_pending = None;
                        }
                    }
                }
                JobMsg::FilesLoaded(target, token, label, entries, skipped, discard) => {
                    let current = self.files_state_mut(target).load_gate.accept(&token);
                    if !current {
                        continue;
                    }
                    let source = token.source;
                    let (dirty, confirmed) = {
                        let state = self.files_state(target);
                        (
                            state.dirty(),
                            discard.is_some() && discard == state.dirty_fingerprint(),
                        )
                    };
                    if dirty && !confirmed {
                        self.warn(
                            "Load finished, but unsaved edits made meanwhile were kept — load again to discard them"
                                .to_owned(),
                        );
                    } else {
                        if skipped > 0 {
                            self.warn(format!(
                                "{skipped} pak(s) unreadable and skipped in the file index."
                            ));
                        }
                        {
                            let state = self.files_state_mut(target);
                            state.entries = entries;
                            state.detail = None;
                            state.detail_pending = None;
                            state.detail_entry = None;
                            state.type_cache = None;
                            state.filter_cache = None;
                            state.source_label = label;
                            state.loaded_source = Some(source);
                        };
                        if target.is_textures() {
                            self.browser.texture_preview = None;
                            self.browser.texture_pending = None;
                        }
                        // Selections reading this index follow
                        // row identity across the reload.
                        self.reresolve_file_selections(target);
                        // If the visible Files/Textures
                        // selection survived, reopen its detail.
                        let visible = match self.browser.kind {
                            BrowserKind::Textures => {
                                Some((BrowserKind::Textures, FilesTarget::Textures))
                            }
                            BrowserKind::Files => Some((BrowserKind::Files, FilesTarget::Shared)),
                            _ => None,
                        };
                        if let Some((kind, visible_target)) = visible
                            && visible_target == target
                            && let Some(index) = self.selected_index(kind)
                            && index < self.files_state(target).entries.len()
                        {
                            self.open_file(target, kind, index);
                        }
                    }
                }
                JobMsg::AdbLoaded(token, label, entries, skipped, discard) => {
                    if !self.adb.load_gate.accept(&token) {
                        continue;
                    }
                    let source = token.source;
                    let dirty = self.adb.dirty || self.files.dirty();
                    let confirmed =
                        discard.is_some() && discard == self.adb.dirty_fingerprint(&self.files);
                    if dirty && !confirmed {
                        self.warn(
                            "ADB load finished, but unsaved edits made meanwhile were kept — load again to discard them"
                                .to_owned(),
                        );
                    } else {
                        if skipped > 0 {
                            self.warn(format!(
                                "{skipped} .adb source(s) unreadable/unparseable and skipped."
                            ));
                        }
                        let had_selection = self.browser.kinds[BrowserKind::Adb]
                            .list
                            .selection
                            .is_some();
                        self.adb.entries = entries;
                        let entries = &self.adb.entries;
                        let kept = self.browser.kinds[BrowserKind::Adb]
                            .list
                            .reresolve(entries, |sel, e| {
                                sel.matches_file(&e.collected.inner, &e.collected.source)
                            });
                        if !had_selection && !kept && !self.adb.entries.is_empty() {
                            self.select_kind_entry(BrowserKind::Adb, 0);
                        }
                        self.adb.filter_cache = None;
                        self.adb.source_label = label;
                        self.adb.loaded_source = Some(source);
                        self.adb.dirty = false;
                        if self.files.dirty() {
                            self.files.detail = None;
                            self.files.detail_entry = None;
                            self.files.detail_pending = None;
                        }
                    }
                }
                JobMsg::SkinPatchDone(result) => match result {
                    Ok(msg) => self.success(msg),
                    Err(e) => self.error_core(&e),
                },
                JobMsg::IconReplaced {
                    mod_id,
                    icon_id,
                    result,
                } => match result {
                    Ok(dds) => {
                        // Verify the target by id before applying
                        // or toasting success: the mod list may
                        // have been rescanned/trashed mid-job.
                        let found = self
                            .forge
                            .as_ref()
                            .and_then(|f| f.mods.iter().position(|m| m.id == mod_id));
                        if let Some(mod_index) = found
                            && let Some(m) =
                                self.forge.as_mut().and_then(|f| f.mods.get_mut(mod_index))
                        {
                            let path = modforge_core::model::ItemPath::new(
                                Some(&format!("{}.pak", m.id)),
                                &format!("Libs/UI/Textures/Icons/{}.dds", icon_id.to_lowercase()),
                            );
                            m.retain_icons(|i| i.path != path);
                            m.push_icon(modforge_core::model::Icon { data: dds, path });
                            if let Some(by_id) = self.icon_cache.get_mut(&Some(mod_index)) {
                                by_id.remove(&icon_id);
                                by_id.remove(&icon_id.to_lowercase());
                            }
                            self.mark_unexported(mod_index);
                            self.success_key("ui_icon_replaced", &[&icon_id]);
                        } else {
                            self.error(format!(
                                "icon target mod {mod_id} is no longer loaded; icon not applied"
                            ));
                        }
                    }
                    Err(e) => self.error_core(&e),
                },
                JobMsg::ClearConfigSubdirDone {
                    name,
                    done_key,
                    failed,
                } => {
                    self.settings_usage = None; // recompute on next settings show
                    if failed == 0 {
                        self.success_key(done_key, &[]);
                    } else {
                        self.error(format!("{failed} item(s) in {name} could not be deleted"));
                    }
                }
                JobMsg::Failed(failure) => {
                    if failure.clears_busy {
                        self.busy = None;
                    }
                    if failure.restore_forge && self.forge.is_none() {
                        // Boot/reload died with the only Forge:
                        // install a minimal one (config only, no
                        // game data) so the user can fix settings
                        // and reload instead of staring at splash.
                        let forge = Forge::new(modforge_core::paths::config_dir());
                        self.on_forge_ready(forge, ctx);
                    }
                    // Error toast mirrors into the bug-report log;
                    // the panic hook already logged the crash with
                    // location + recovery dump.
                    self.error(format!(
                        "Background job failed ({}): {}",
                        failure.job, failure.message
                    ));
                }
                JobMsg::KcdDone(result) => {
                    let ok = result.is_ok();
                    self.kcd_log = result.unwrap_or_else(|lines| lines);
                    if ok {
                        self.success_key("ui_kcd_success_message", &[]);
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                            egui::UserAttentionType::Informational,
                        ));
                    } else {
                        self.error_key("ui_kcd_failed_message", &[""]);
                    }
                }
            }
        }
        if self.pending_rescan_mods && self.busy.is_none() {
            self.pending_rescan_mods = false;
            self.rescan_mods();
        }
        if self.pending_reload_all && self.busy.is_none() {
            self.pending_reload_all = false;
            self.reload_all();
        }
    }

    /// Swap worker-loaded game data in + invalidate caches
    /// keyed on item/localization data.
    fn apply_game_data_loaded(&mut self, data: modforge_core::services::GameData) {
        for warning in &data.load_warnings {
            self.warn(warning.clone());
        }
        if let Some(forge) = &mut self.forge {
            forge.apply_game_data(data);
        }
        self.items_generation = self.items_generation.wrapping_add(1);
        self.icon_cache.clear();
        self.lang_cache = None;
        self.lang_filtered = None;
    }

    /// Swap a rescanned mod list in. Mods with unexported
    /// edits (or a dirty mod form) are preserved in memory
    /// instead of being overwritten by the scan — rescan,
    /// Refresh all, and the automatic rescan after
    /// Install/Restore must never silently discard work.
    /// A preserved mod missing from the scan (created or
    /// merged in memory, or deleted on disk) is kept too.
    /// Clean mods take the scanned version, so installs and
    /// external edits still appear.
    fn apply_mods_loaded(&mut self, mut mods: Vec<ModData>, old: &[String]) {
        for warning in mods.iter().flat_map(|m| &m.load_warnings) {
            self.warn(warning.clone());
        }
        let form_dirty_mod = if self.mod_form_dirty() {
            self.edit_mod
        } else {
            None
        };
        let mut preserved: Vec<String> = Vec::new();
        if let Some(forge) = &mut self.forge {
            let old_mods = std::mem::take(&mut forge.mods);
            for (index, old_mod) in old_mods.into_iter().enumerate() {
                if self.unexported.contains_key(&old_mod.id) || form_dirty_mod == Some(index) {
                    preserved.push(old_mod.id.clone());
                    if let Some(slot) = mods.iter_mut().find(|m| m.id == old_mod.id) {
                        *slot = old_mod;
                    } else {
                        mods.push(old_mod);
                    }
                }
            }
            forge.apply_mods(mods);
        }
        if !preserved.is_empty() {
            self.warn(format!(
                "Kept unexported edits for {} instead of rescanning over them — export to write them to disk",
                preserved.join(", ")
            ));
        }
        // Reconcile: flags for mods no longer loaded (trashed,
        // vanished clean) must not strand the quit guard.
        let loaded = self.mod_ids();
        self.unexported.retain(|id, _| loaded.contains(id));
        self.items_generation = self.items_generation.wrapping_add(1);
        // Icons are keyed by mod index and misses are cached:
        // after a rescan the same index may be another mod
        // (or same mod, changed art).
        self.icon_cache.clear();
        self.remap_after_rescan(old);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let started = Instant::now();
        self.ui_inner(ui);
        // Slow-frame logging (no overlay): slow frames land in
        // modforge.log with the page name, at most once a second,
        // so jank regressions are visible in bug reports without
        // spamming the log during a sustained stall. Debug builds
        // (what gets run day to day) use the 16ms frame budget so
        // UI-thread blocking shows up in practice; release builds
        // only flag egregious 50ms+ stalls.
        let elapsed = started.elapsed();
        let slow = if cfg!(debug_assertions) { 16 } else { 50 };
        if elapsed > std::time::Duration::from_millis(slow)
            && self
                .last_slow_frame_log
                .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1))
        {
            self.last_slow_frame_log = Some(Instant::now());
            self.log.warn(&format!(
                "slow frame: {:.1}ms on page {:?}",
                elapsed.as_secs_f64() * 1000.0,
                self.page
            ));
        }
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Navigation history clears on close (session-only).
        self.nav_history.clear();
        self.nav_history_pos = None;
        if let Some(forge) = &self.forge {
            let _ = forge.save_user_config();
        }
    }
}

impl App {
    fn ui_inner(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.egui_ctx = Some(ctx.clone());
        // Scrollbar/slider drags that leave the window used to stick:
        // egui never saw the release, the widget stayed captured and
        // unresponsive on re-entry, then jumped on the next release.
        // End the drag at the window edge instead.
        let stuck_drag = ctx.input(|i| {
            if !i.pointer.primary_down() {
                return None;
            }
            let pos = i.pointer.latest_pos()?;
            let rect = i.viewport_rect();
            (!rect.expand(2.0).contains(pos)).then(|| rect.clamp(pos))
        });
        if let Some(pos) = stuck_drag {
            ctx.input_mut(|i| {
                i.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                });
            });
            ctx.request_repaint();
        }
        self.poll_jobs(&ctx);
        if self.close_state == CloseState::Open
            && ctx.input(|i| i.viewport().close_requested())
            && self.has_unsaved()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.modal.is_none() {
                let title = self.t("ui_unsaved_changes_title");
                let body = self.t("ui_discard_changes_confirm");
                self.confirm(title, body, ConfirmAction::QuitAnyway);
            }
        }
        // QOL shortcuts: Ctrl/Cmd+F focuses the page search, Esc goes back
        let (find, esc, save) = ctx.input(|i| {
            (
                i.modifiers.command && i.key_pressed(egui::Key::F),
                i.key_pressed(egui::Key::Escape),
                i.modifiers.command && i.key_pressed(egui::Key::S),
            )
        });
        if save && self.modal.is_none() {
            self.save_current_page();
        }
        if find && self.modal.is_none() {
            let id = match self.page {
                Page::Mods => "mod_search",
                Page::Browser => self.browser.kind.search_id(),
                Page::Config => "config_search",
                _ => "",
            };
            if !id.is_empty() {
                #[allow(deprecated, reason = "must match TextEdit::id_source")]
                ctx.memory_mut(|m| m.request_focus(egui::Id::unique(id)));
            }
        }
        if self.close_state == CloseState::Closing {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if esc && self.modal.is_some() {
            // Esc cancels the modal (never confirms it).
            self.modal = None;
            self.clear_parked_pending();
        } else if esc && self.page != Page::Home {
            self.navigate_back();
        }
        // Unified history: mouse side buttons (Extra1 = back,
        // Extra2 = forward) and Alt+Left/Right, on every page.
        if self.modal.is_none() {
            let (back, forward) = ctx.input(|i| {
                (
                    i.pointer.button_pressed(egui::PointerButton::Extra1)
                        || (i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft)),
                    i.pointer.button_pressed(egui::PointerButton::Extra2)
                        || (i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight)),
                )
            });
            if back {
                self.navigate_history(-1);
            } else if forward {
                self.navigate_history(1);
            }
        }
        if self.forge.is_none() {
            splash(ui);
            // Toasts must show here too: a boot-job failure and
            // the recovery-dump notice both land before any page
            // renders, and toasts expire after a few seconds.
            self.toasts_ui(&ctx);
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        egui::Panel::left("sidebar")
            .exact_size(200.0)
            .frame(egui::Frame::new().fill(SURFACE).inner_margin(8.0))
            .show(ui, |ui| self.sidebar(ui));
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ui, |ui| {
                self.page_width = ui.available_width();
                self.page_height = ui.available_height();
                if self.page == Page::Browser {
                    // Browser never page-scrolls: header and
                    // controls stay put, the list and the
                    // detail pane scroll independently.
                    self.page_scroll_offset = 0.0;
                    self.pending_scroll_restore = None;
                    self.page_ui(ui);
                    return;
                }
                let mut page_scroll = egui::ScrollArea::vertical()
                    .id_salt("page")
                    .auto_shrink([false, false]);
                if let Some((offset, _)) = self.pending_scroll_restore {
                    page_scroll = page_scroll.vertical_scroll_offset(offset);
                }
                let page_output = page_scroll.show(ui, |ui| self.page_ui(ui));
                self.page_scroll_offset = page_output.state.clamped_offset().y;
                if let Some((offset, frames)) = self.pending_scroll_restore {
                    // Re-apply for a few frames: content
                    // height can settle after the jump and
                    // clamp a one-shot restore.
                    self.pending_scroll_restore =
                        if frames <= 1 || (self.page_scroll_offset - offset).abs() < 0.5 {
                            None
                        } else {
                            Some((offset, frames - 1))
                        };
                }
            });
        self.toasts_ui(&ctx);
        self.modal_ui(&ctx);
        self.refresh_recovery_snapshot();
        if self.busy.is_some() || !self.toasts.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
    }
}

impl App {
    pub fn add_bundle_to_mod(&mut self, items: &[ModItem], mod_index: usize, ids: BundleIds) {
        let Some(forge) = &self.forge else { return };
        let Some(target) = forge.mods.get(mod_index) else {
            self.warn_key("ui_select_mod_first", &[]);
            return;
        };
        let target_id = target.id.clone();
        let target_name = target.name.clone();
        let cloned;
        let to_add: &[ModItem] = if ids == BundleIds::AssignNew {
            let mut taken: std::collections::HashSet<(&str, &str)> = forge
                .game
                .items
                .iter()
                .chain(forge.mods.iter().flat_map(|m| m.items.iter()))
                .map(|i| (i.entry.class, i.id.as_str()))
                .collect();
            taken.extend(items.iter().map(|i| (i.entry.class, i.id.as_str())));
            cloned = modforge_core::relations::clone_bundle(items, &taken);
            &cloned
        } else {
            items
        };
        let count = to_add.len();
        if let Some(m) = self.forge.as_mut().and_then(|f| f.mods.get_mut(mod_index)) {
            // deep_copy only needs the target id; don't clone the whole mod
            let stub = ModData::new(&target_id, "", "", "", "", "");
            m.add_items(
                to_add
                    .iter()
                    .map(|item| modforge_core::services::deep_copy_item(item, &stub)),
            );
        }
        self.mark_unexported(mod_index);
        self.success(format!("Added {count} related item(s) to {target_name}"));
    }

    pub fn add_item_to_mod(&mut self, item: &ModItem, mod_index: usize) {
        let Some(forge) = &mut self.forge else { return };
        let Some(target) = forge.mods.get(mod_index) else {
            self.warn_key("ui_select_mod_first", &[]);
            return;
        };
        let copy = modforge_core::services::deep_copy_item(item, target);
        let name = target.name.clone();
        if let Some(m) = forge.mods.get_mut(mod_index) {
            m.add_item(copy);
        }
        self.mark_unexported(mod_index);
        self.success_key("ui_item_added_to_mod", &[&name]);
    }
}

#[cfg(test)]
mod tests;
