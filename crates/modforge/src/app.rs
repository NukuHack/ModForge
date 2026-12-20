//! App shell: sidebar navigation, toasts, modals, background jobs.
//! Palette and page set mirror the Swing version; window chrome is native
//! (the Swing custom title bar broke Wayland/macOS conventions).

use modforge_core::conflicts::{ConflictPrefs, ConflictReport, ScanResult};
use modforge_core::image::KcdPrefs;
use modforge_core::language::Language;
use modforge_core::model::{ModData, ModItem};
use modforge_core::mods::Loadouts;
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
    Items,
    ItemEdit,
    Storm,
    Lang,
    LangEdit,
    Archive,
    KcdConverter,
    Loadouts,
    Conflicts,
    Audio,
    Skin,
    Merge,
    Scripts,
    Config,
    Settings,
    Materials,
    Files,
    Adb,
    /// Unified browser over the item/storm/localization/texture/
    /// audio/material/file/adb/script kinds (see `BrowserKind`).
    /// The old per-kind variants above stay as redirect targets:
    /// `navigate` maps them onto Browser with the matching kind,
    /// so internal links keep working; the sidebar lists only
    /// Browser.
    Browser,
}

impl Page {
    /// Every page, in declaration order (smoke tests render each).
    #[cfg(test)]
    pub const ALL: [Page; 22] = [
        Page::Home,
        Page::Mods,
        Page::ModEdit,
        Page::Items,
        Page::ItemEdit,
        Page::Storm,
        Page::Lang,
        Page::LangEdit,
        Page::Archive,
        Page::KcdConverter,
        Page::Loadouts,
        Page::Conflicts,
        Page::Audio,
        Page::Skin,
        Page::Merge,
        Page::Scripts,
        Page::Config,
        Page::Settings,
        Page::Materials,
        Page::Files,
        Page::Adb,
        Page::Browser,
    ];

    pub const fn title_key(self) -> &'static str {
        // in enum declaration order
        [
            "ui_home",
            "ui_mods",
            "ui_mod_edit",
            "ui_items",
            "ui_item_edit",
            "ui_storm",
            "ui_localization",
            "ui_localization_edit",
            "ui_archive_title",
            "ui_kcd_title",
            "ui_loadouts",
            "ui_conflicts",
            "ui_audio",
            "ui_skin",
            "ui_merge",
            "ui_scripts",
            "ui_config",
            "ui_settings",
            "ui_materials",
            "ui_files",
            "ui_adb",
            "ui_browser",
        ][self as usize]
    }
}

/// What the unified Browser page is browsing. Each kind reuses
/// its old page body as the Specific view; the Generic view is
/// the Files page with a type-filter preset (see
/// `App::set_browser`).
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

    pub const fn title_key(self) -> &'static str {
        match self {
            BrowserKind::Files => "ui_files",
            BrowserKind::Items => "ui_items",
            BrowserKind::Storm => "ui_storm",
            BrowserKind::Localization => "ui_localization",
            BrowserKind::Textures => "ui_textures",
            BrowserKind::Audio => "ui_audio",
            BrowserKind::Materials => "ui_materials",
            BrowserKind::Adb => "ui_adb",
            BrowserKind::Scripts => "ui_scripts",
        }
    }

    /// Files-page type filter for the Generic view. `xml` matches
    /// the whole XML kind (mtl/adb/ent included), so Materials
    /// and Adb narrow to their own extension; `audio` is the
    /// kind name (ogg/wav/bank/fsb/mp3).
    pub const fn generic_type_filter(self) -> &'static str {
        match self {
            BrowserKind::Files => "",
            BrowserKind::Items | BrowserKind::Storm | BrowserKind::Localization => "xml",
            BrowserKind::Textures => "dds,dds.*",
            BrowserKind::Audio => "audio",
            BrowserKind::Materials => "mtl",
            BrowserKind::Adb => "adb",
            BrowserKind::Scripts => "lua,ent",
        }
    }

    /// Slot in `BrowserState::item_states` for kinds sharing
    /// the Items body.
    pub const fn item_slot(self) -> Option<usize> {
        match self {
            BrowserKind::Items => Some(0),
            BrowserKind::Storm => Some(1),
            _ => None,
        }
    }

    /// Ctrl+F target: the search field of the active view.
    pub const fn search_id(self, view: BrowserView) -> &'static str {
        match (self, view) {
            (_, BrowserView::Generic)
            | (BrowserKind::Files | BrowserKind::Textures, BrowserView::Specific) => "files_search",
            (BrowserKind::Items | BrowserKind::Storm, BrowserView::Specific) => "item_search",
            (BrowserKind::Localization, BrowserView::Specific) => "lang_search",
            (BrowserKind::Audio, BrowserView::Specific) => "audio_search",
            (BrowserKind::Materials, BrowserView::Specific) => "materials_search",
            (BrowserKind::Adb, BrowserView::Specific) => "adb_search",
            (BrowserKind::Scripts, BrowserView::Specific) => "scripts_search",
        }
    }
}

/// Specific = the kind's own editor page body; Generic = the
/// Files page (XML tree editor / text / hex / clone / extract)
/// preset to the kind's file types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BrowserView {
    #[default]
    Specific,
    Generic,
}

/// Per-kind Files-list state. Files/Textures and every
/// kind's Generic view share one Files page body and one
/// loaded index, but each kind keeps its own search, type
/// filter, selection and source: opening Textures must not
/// rewrite the Files type filter (and vice versa), and the
/// Specific/Generic toggle must not touch any of it.
#[derive(Default, Clone)]
pub struct KindFileState {
    pub search: String,
    pub type_filter: String,
    pub selected: Option<usize>,
    pub source: crate::pages::PageSource,
    /// Preset applied once, on first visit; afterwards the
    /// user's own filter text is what gets restored.
    pub visited: bool,
}

/// Per-kind Items-list state (Items vs Storm share the body).
#[derive(Default, Clone)]
pub struct KindItemState {
    pub search: String,
    pub type_filter: Option<&'static modforge_core::model::ItemEntry>,
    pub selected: Option<ModItem>,
    pub source: Option<usize>,
    pub visited: bool,
}

#[derive(Default)]
pub struct BrowserState {
    pub kind: BrowserKind,
    pub view: BrowserView,
    /// Saved Files-list state per kind, indexed by kind.
    pub file_states: [KindFileState; 9],
    /// Saved Items-list state: [Items, Storm].
    pub item_states: [KindItemState; 2],
    /// Decoded DDS preview for the Textures kind, cached by
    /// file location (failures cached too, so a broken texture
    /// is not re-decoded every frame).
    pub texture_preview: Option<TexturePreview>,
    /// Location a DDS decode is running for (worker thread);
    /// stale results for a deselected texture are dropped.
    pub texture_pending: Option<String>,
    /// Files→Specific jump waiting for its kind to load:
    /// (kind, inner path). Applied by the Browser page as
    /// soon as the target kind's data lands, then cleared.
    pub pending_jump: Option<(BrowserKind, String)>,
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
    /// (path, label, textures-state target)
    LoadFiles(PathBuf, String, bool),
    LoadAdb(PathBuf, String),
    /// (index, textures-state target, expected source,
    /// expected inner path — verified on confirm, as above)
    OpenFile(usize, bool, String, String),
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
/// kind/view + selected item (when on Items/Storm). Covers
/// every page, in-memory only, cleared on close.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavEntry {
    pub page: Page,
    pub kind: BrowserKind,
    pub view: BrowserView,
    pub item: Option<ItemHistoryEntry>,
}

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
    pub mod_form: crate::pages::ModForm,
    // items
    pub item_source: Option<usize>, // None = base game
    pub item_type_filter: Option<&'static modforge_core::model::ItemEntry>,
    pub item_search: String,
    // Owned snapshot (detail takes it out for the frame and puts it
    // back); a pool index/handle would change what survives edits,
    // deletes and rescans.
    pub selected_item: Option<ModItem>,
    /// Unified session-only navigation history (all pages):
    /// cleared on app close, never persisted.
    pub nav_history: Vec<NavEntry>,
    pub nav_history_pos: Option<usize>,
    /// Suppress recording while applying a history entry or
    /// while navigate() composes a kind switch + page switch.
    pub nav_suppress: bool,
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
    // lang browser
    pub lang_source: Option<usize>,
    pub lang_choice: Language,
    pub lang_type_filter: LangTypeFilter,
    pub lang_search: String,
    pub lang_selected: Option<LangRow>,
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
    pub files: crate::pages::FilesState,
    /// Textures kind's own index/state, independent of Files:
    /// loading/unloading one never affects the other. The
    /// Files body renders it by swapping it into `files`
    /// (see `with_textures_state`).
    pub textures: crate::pages::FilesState,
    /// True while the Textures state is swapped into `files`
    /// (render/load/save), so jobs and discards land in the
    /// right state.
    pub files_target_textures: bool,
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
            mod_form: Default::default(),
            item_source: None,
            item_type_filter: None,
            item_search: String::new(),
            selected_item: None,
            nav_history: Vec::new(),
            nav_history_pos: None,
            nav_suppress: false,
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
            lang_source: None,
            lang_choice: Language::ENGLISH,
            lang_type_filter: LangTypeFilter::All,
            lang_search: String::new(),
            lang_selected: None,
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
            files_target_textures: false,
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
    pub fn game_running_gate(&mut self, action: ConfirmAction, gate: GameRunningGate) -> bool {
        if gate == GameRunningGate::Confirmed {
            return true;
        }
        if !modforge_core::game_process::is_kcd2_running() {
            return true;
        }
        let title = self.t("ui_game_running_title");
        let body = self.t(match action {
            ConfirmAction::ExportAnyway { .. } => "ui_game_running_export_confirm",
            _ => "ui_game_running_install_confirm",
        });
        self.confirm(title, body, action);
        false
    }

    pub fn navigate(&mut self, page: Page) {
        // Legacy per-kind pages redirect onto the unified
        // Browser (matching kind, Specific view), so home
        // buttons and internal links keep working. The kind
        // switch applies even when already on Browser.
        let (page, kind) = match page {
            Page::Items => (Page::Browser, Some(BrowserKind::Items)),
            Page::Lang => (Page::Browser, Some(BrowserKind::Localization)),
            Page::Audio => (Page::Browser, Some(BrowserKind::Audio)),
            Page::Materials => (Page::Browser, Some(BrowserKind::Materials)),
            Page::Files => (Page::Browser, Some(BrowserKind::Files)),
            Page::Adb => (Page::Browser, Some(BrowserKind::Adb)),
            Page::Scripts => (Page::Browser, Some(BrowserKind::Scripts)),
            other => (other, None),
        };
        let before = self.nav_snapshot();
        if let Some(kind) = kind {
            let suppress = self.nav_suppress;
            self.nav_suppress = true;
            self.set_browser(kind, BrowserView::Specific);
            self.nav_suppress = suppress;
        }
        if page == self.page {
            if self.nav_snapshot() != before {
                self.record_nav();
            }
            return;
        }
        self.source_page = self.page;
        self.page = page;
        self.record_nav();
        let title = self.t(page.title_key());
        self.info_key("ui_navigate_page", &[&title]);
    }

    /// Switch Browser kind/view, applying the view's filter
    /// preset. Only filters move: every kind's loaded data and
    /// dirty edits live in their own state and persist across
    /// switches (dirty confirms on load still guard reloads).
    /// Nothing loads here — presets filter what is already
    /// loaded, the Load buttons stay the deliberate trigger.
    pub fn set_browser(&mut self, kind: BrowserKind, view: BrowserView) {
        if self.browser.kind == kind {
            // Specific/Generic toggle: only the right-side view
            // changes. List, search, type filter, selection and
            // source are exactly as they were.
            if self.browser.view != view {
                self.browser.view = view;
                self.record_nav();
            }
            return;
        }
        // Save the outgoing kind's shared-body state, restore
        // the incoming kind's own. Each kind is independent:
        // Textures never rewrites the Files type filter,
        // Storm never rewrites the Items search.
        let old = self.browser.kind;
        // Textures has its own FilesState (independent index);
        // other kinds share the Files body state slots.
        if old != BrowserKind::Textures {
            self.browser.file_states[old as usize] = KindFileState {
                search: std::mem::take(&mut self.files.search),
                type_filter: std::mem::take(&mut self.files.type_filter),
                selected: self.files.selected,
                source: self.files.source.clone(),
                visited: true,
            };
        }
        if let Some(slot) = old.item_slot() {
            self.browser.item_states[slot] = KindItemState {
                search: std::mem::take(&mut self.item_search),
                type_filter: self.item_type_filter,
                selected: self.selected_item.clone(),
                source: self.item_source,
                visited: true,
            };
        }
        self.browser.kind = kind;
        self.browser.view = view;
        if kind == BrowserKind::Textures {
            // First visit only: preset to DDS types. The rest
            // of the state (index, selection, source) is the
            // textures state's own and stays put.
            if !self.browser.file_states[kind as usize].visited {
                self.browser.file_states[kind as usize].visited = true;
                kind.generic_type_filter()
                    .clone_into(&mut self.textures.type_filter);
            }
        } else {
            let saved = self.browser.file_states[kind as usize].clone();
            self.files.search = saved.search;
            self.files.type_filter = if saved.visited {
                saved.type_filter
            } else {
                // First visit only: preset to the kind's types.
                kind.generic_type_filter().to_owned()
            };
            self.files.selected = saved.selected;
            self.files.source = saved.source;
            self.files.filter_cache = None;
        }
        if let Some(slot) = kind.item_slot() {
            let saved = self.browser.item_states[slot].clone();
            self.item_search = saved.search;
            self.item_type_filter = if saved.visited {
                saved.type_filter
            } else if kind == BrowserKind::Storm {
                modforge_core::model::ItemEntry::by_class("Storm")
            } else {
                None
            };
            self.selected_item = saved.selected;
            self.item_source = saved.source;
            self.filter_cache = None;
            self.detail_cache = None;
        }
        self.record_nav();
    }

    fn nav_snapshot(&self) -> NavEntry {
        NavEntry {
            page: self.page,
            kind: self.browser.kind,
            view: self.browser.view,
            item: self.selected_item.as_ref().map(|item| ItemHistoryEntry {
                mod_id: self.item_source.and_then(|i| {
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
        let entry = self.nav_snapshot();
        if let Some(pos) = self.nav_history_pos {
            if self.nav_history.get(pos) == Some(&entry) {
                return;
            }
            self.nav_history.truncate(pos + 1);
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
        let mut pos = current as isize + delta;
        while pos >= 0 && (pos as usize) < self.nav_history.len() {
            let entry = self.nav_history[pos as usize].clone();
            // Resolve the item first: gone = drop entry and
            // keep walking; not loaded yet = stay put.
            let resolved = match &entry.item {
                None => Ok(None),
                Some(item) => self.resolve_history_entry(item).map(Some),
            };
            match resolved {
                Err(()) => return,
                Ok(None) if entry.item.is_some() => {
                    self.nav_history.remove(pos as usize);
                    if delta < 0 {
                        pos -= 1;
                    }
                }
                Ok(item) => {
                    self.nav_suppress = true;
                    self.page = entry.page;
                    self.set_browser(entry.kind, entry.view);
                    if let Some(Some((source, item))) = item {
                        self.item_source = source;
                        self.selected_item = Some(item);
                    }
                    self.nav_suppress = false;
                    self.nav_history_pos = Some(pos as usize);
                    return;
                }
            }
        }
    }

    /// Run `f` with the Textures state swapped into `files`
    /// (the Files body and its load/save paths operate on
    /// `files`); job/discard targets are tagged meanwhile.
    pub fn with_textures_state<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        std::mem::swap(&mut self.files, &mut self.textures);
        self.files_target_textures = true;
        let result = f(self);
        self.files_target_textures = false;
        std::mem::swap(&mut self.files, &mut self.textures);
        result
    }

    pub fn navigate_back(&mut self) {
        let dirty = self.editors_dirty();
        if dirty {
            let title = self.t("ui_unsaved_changes_title");
            let body = self.t("ui_discard_changes_confirm");
            let action = ConfirmAction::DiscardAndGo(self.source_page);
            self.confirm(title, body, action);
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
                .scripts
                .selected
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
        self.materials.pending_source = None;
        self.files.pending_source = None;
        self.files.pending_write = None;
        self.textures.pending_source = None;
        self.textures.pending_write = None;
        self.adb.pending_source = None;
        self.adb.pending_write = None;
        self.audio.pending_write = None;
        self.audio.pending_source = None;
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
        // Generic detail of a file edited in its Specific
        // editor (or overwritten) must re-read, not show the
        // pre-edit XML. Dirty Generic edits are the user's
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
        for source in [
            &mut self.files.source,
            &mut self.textures.source,
            &mut self.materials.source,
            &mut self.adb.source,
            &mut self.audio.source,
        ] {
            let taken = std::mem::take(source);
            *source = taken.remapped(remap);
        }
        self.item_source = remap(self.item_source);
        self.lang_source = remap(self.lang_source);
        // Scripts source indices remap too (they were missed:
        // after a rescan the Lua page could point at a
        // different mod than the one its scripts came from).
        self.scripts.source = self.scripts.source.remapped(remap);
        self.scripts.loaded_source = self.scripts.loaded_source.map(|s| s.remapped(remap));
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
        self.scripts.loaded = self.scripts.loaded_source == Some(self.scripts.source);
        for loaded in [
            &mut self.materials.loaded_source,
            &mut self.files.loaded_source,
            &mut self.textures.loaded_source,
            &mut self.adb.loaded_source,
            &mut self.audio.loaded_source,
            &mut self.materials.pending_source,
            &mut self.files.pending_source,
            &mut self.textures.pending_source,
            &mut self.adb.pending_source,
            &mut self.audio.pending_source,
        ] {
            *loaded = loaded.take().map(|s| s.remapped(remap));
        }
        // Saved per-kind Browser states carry their own
        // source/selection: remap them too, or returning to
        // a kind restores whichever mod now sits at the old
        // index. A vanished mod clears its saved selection.
        for state in &mut self.browser.file_states {
            let before = state.source.clone();
            let taken = std::mem::take(&mut state.source);
            state.source = taken.remapped(remap);
            if state.source != before {
                state.selected = None;
            }
        }
        for state in &mut self.browser.item_states {
            let before = state.source;
            state.source = remap(state.source);
            if state.source != before {
                state.selected = None;
            }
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
                        | ConfirmAction::DeleteItem { mod_index: i, .. },
                    ..
                }
                | Modal::AddToMod { selected: i, .. }
                | Modal::AddBundleToMod { selected: i, .. }
                | Modal::ExportCheck { mod_index: i, .. }
                | Modal::ExportPreview { mod_index: i, .. },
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
        if self.item_source.is_none() {
            self.selected_item = None;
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

    /// Select an item and record it in the history log (consecutive
    /// duplicates collapse). All user-driven selection goes through here.
    /// Select an item that came from `source` (None = base
    /// game): the source moves with the selection, so Edit /
    /// Delete / history act on where the row actually lives,
    /// not on whatever source was browsed before the jump.
    pub fn select_item_from(&mut self, source: Option<usize>, item: ModItem) {
        self.item_source = source;
        self.select_item(item);
    }

    pub fn select_item(&mut self, item: ModItem) {
        let mod_id = self.item_source.and_then(|i| {
            self.forge
                .as_ref()
                .and_then(|f| f.mods.get(i))
                .map(|m| m.id.clone())
        });
        let entry = ItemHistoryEntry {
            mod_id,
            class: item.entry.class.to_owned(),
            id: item.id.clone(),
        };
        let _ = entry;
        self.selected_item = Some(item);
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
        self.lang_choice = forge.user_config.language;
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
                    if generation == self.items_generation && source == self.item_source {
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
                            self.lang_choice = forge.user_config.language;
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
                        self.scripts.entities_loaded = true;
                        self.scripts.entity_selected = None;
                    }
                }
                JobMsg::JobDone => {
                    self.busy = None;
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
                    // Never clobber an open confirm: toast instead.
                    if self.modal.is_some() {
                        self.success(format!("{title}: {body}"));
                    } else {
                        self.modal = Some(Modal::Message { title, body });
                    }
                }
                JobMsg::MergePlanDone(result) => match result {
                    Ok(plan) => {
                        self.merge.choices.clear();
                        self.merge.identical = plan.identical_duplicates();
                        self.merge.plan = Some(*plan);
                    }
                    Err(e) => self.error_core(&e),
                },
                JobMsg::MergeDone(dest, result) => match result {
                    Ok(report) => self.success(format!(
                        "Merged {} entries ({} conflicts resolved) into {}",
                        report.entries,
                        report.conflicts_resolved,
                        dest.display()
                    )),
                    Err(e) => self.error_core(&e),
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
                    self.audio.entries = entries;
                    self.audio.selected = (!self.audio.entries.is_empty()).then_some(0);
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
                                    .audio
                                    .selected
                                    .and_then(|i| self.audio.entries.get(i))
                                    .is_some_and(|e| e.location() == location)
                            {
                                self.audio.probe = Some((location.clone(), duration));
                            }
                        }
                        self.audio.waveform = Some((location, peaks, duration));
                    }
                }
                JobMsg::FileDetailLoaded(textures, location, detail) => {
                    // detail_entry was set at spawn (Files/
                    // Textures selection or a kind's Generic
                    // entry); pending match in the target state
                    // means it is still wanted.
                    let state = if textures {
                        &mut self.textures
                    } else {
                        &mut self.files
                    };
                    if state.detail_pending.as_deref() == Some(location.as_str()) {
                        state.detail_pending = None;
                        state.detail = Some(*detail);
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
                    // landing result (Specific or Generic),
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
                        self.materials.entries = entries;
                        self.materials.selected = (!self.materials.entries.is_empty()).then_some(0);
                        self.materials.material_index = 0;
                        self.materials.filter_cache = None;
                        self.materials.source_label = label;
                        self.materials.loaded_source = Some(source);
                        self.materials.dirty = false;
                        if self.files.dirty() {
                            // The confirmed-discarded Generic
                            // detail goes with the old entries.
                            self.files.detail = None;
                            self.files.detail_entry = None;
                            self.files.detail_pending = None;
                        }
                    }
                }
                JobMsg::FilesLoaded(textures, token, label, entries, skipped, discard) => {
                    // Files/Textures gates are independent, like
                    // their indexes.
                    let current = if textures {
                        self.textures.load_gate.accept(&token)
                    } else {
                        self.files.load_gate.accept(&token)
                    };
                    if !current {
                        continue;
                    }
                    let source = token.source;
                    // Files and Textures indexes are independent:
                    // the landing touches only its target state.
                    let (dirty, confirmed) = if textures {
                        (
                            self.textures.dirty(),
                            discard.is_some() && discard == self.textures.dirty_fingerprint(),
                        )
                    } else {
                        (
                            self.files.dirty(),
                            discard.is_some() && discard == self.files.dirty_fingerprint(),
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
                        let state = if textures {
                            &mut self.textures
                        } else {
                            &mut self.files
                        };
                        state.entries = entries;
                        state.selected = None;
                        state.detail = None;
                        state.detail_pending = None;
                        state.detail_entry = None;
                        state.type_cache = None;
                        state.filter_cache = None;
                        state.source_label = label;
                        state.loaded_source = Some(source);
                        if textures {
                            self.browser.texture_preview = None;
                            self.browser.texture_pending = None;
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
                        self.adb.entries = entries;
                        self.adb.selected = (!self.adb.entries.is_empty()).then_some(0);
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
                            m.icons.retain(|i| i.path != path);
                            m.icons.push(modforge_core::model::Icon { data: dds, path });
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
        if find {
            let id = match self.page {
                Page::Mods => "mod_search",
                Page::Browser => self.browser.kind.search_id(self.browser.view),
                Page::Items => "item_search",
                Page::Lang => "lang_search",
                Page::Config => "config_search",
                Page::Scripts => "scripts_search",
                Page::Audio => "audio_search",
                Page::Materials => "materials_search",
                Page::Files => "files_search",
                Page::Adb => "adb_search",
                _ => "",
            };
            if !id.is_empty() {
                #[allow(deprecated, reason = "must match TextEdit::id_source")]
                ctx.memory_mut(|m| m.request_focus(egui::Id::new(id)));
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
                egui::ScrollArea::vertical()
                    .id_salt("page")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.page_ui(ui));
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
mod job_panic_tests {
    use super::*;

    #[test]
    fn panicking_job_reports_failed_instead_of_silence() {
        let (tx, rx) = channel();
        run_job_catching(
            &tx,
            "test job".to_owned(),
            true,
            JobRecovery::RestoreForge,
            |_tx| panic!("boom {}", 42),
        );
        match rx.try_recv() {
            Ok(JobMsg::Failed(failure)) => {
                assert_eq!(failure.job, "test job");
                assert_eq!(failure.message, "boom 42");
                assert!(failure.clears_busy);
                assert!(failure.restore_forge);
            }
            _ => panic!("expected JobMsg::Failed"),
        }
    }

    #[test]
    fn successful_job_sends_result_then_done() {
        let (tx, rx) = channel();
        run_job_catching(&tx, "test job".to_owned(), true, JobRecovery::None, |tx| {
            let _ = tx.send(JobMsg::ArchiveDone(Ok("done".to_owned())));
        });
        assert!(matches!(
            rx.try_recv(),
            Ok(JobMsg::ArchiveDone(Ok(text))) if text == "done"
        ));
        assert!(
            matches!(rx.try_recv(), Ok(JobMsg::JobDone)),
            "busy clears on JobDone after the result"
        );
        assert!(rx.try_recv().is_err(), "no spurious failure message");
    }
}

#[cfg(test)]
mod smoke_tests {
    use super::*;
    use egui_kittest::Harness;

    fn test_app() -> App {
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        install_fonts(&ctx, Vec::new());
        let (tx, rx) = channel();
        let dir = std::env::temp_dir().join(format!("modforge-smoke-{}", std::process::id()));
        let log = modforge_core::log::LogFile::in_config_dir(&dir);
        let mut app = App::blank(&ctx, tx, rx, log);
        app.ensure_ui_language(Language::ENGLISH);
        app.forge = Some(Forge::new(dir));
        app
    }

    fn render(app: App) {
        // Install the app fonts (symbols subset) into the
        // harness context, or glyphs like ▶ panic as missing.
        let mut harness = Harness::builder()
            .with_size(egui::Vec2::new(1280.0, 800.0))
            // Emoji in test data has no glyph in the embedded
            // subsets; accessibility checking stays ON so unnamed
            // widgets fail CI.
            .allow_missing_glyphs()
            .with_context_setup(|ctx| {
                apply_theme(ctx);
                install_fonts(ctx, Vec::new());
            })
            .build_ui_state(|ui, app: &mut App| app.ui_inner(ui), app);
        // Bounded steps, not run(): the splash spinner repaints
        // forever by design. Three frames settle caches/layout.
        harness.run_steps(3);
    }

    #[test]
    fn toasts_cap_and_decay_faster_when_many() {
        assert!((toast_lifetime(1) - 3.5).abs() < f32::EPSILON);
        assert!(toast_lifetime(10) < toast_lifetime(2));
        assert!(toast_lifetime(10) >= 0.4);
        let mut app = test_app();
        for i in 0..30 {
            app.toast(ToastKind::Info, format!("t{i}"));
        }
        assert_eq!(app.toasts.len(), MAX_TOASTS);
        assert_eq!(app.toasts.last().map(|t| t.text.as_str()), Some("t29"));
        // Sticky toasts survive the cap while info ones drop.
        let mut app = test_app();
        app.toast(ToastKind::Error, "keep".to_owned());
        for i in 0..30 {
            app.toast(ToastKind::Info, format!("t{i}"));
        }
        assert_eq!(app.toasts.len(), MAX_TOASTS);
        assert!(app.toasts.iter().any(|t| t.text == "keep"));
    }

    #[test]
    fn splash_renders_without_forge() {
        let ctx = egui::Context::default();
        let (tx, rx) = channel();
        let dir = std::env::temp_dir().join(format!("modforge-smoke-{}", std::process::id()));
        let log = modforge_core::log::LogFile::in_config_dir(&dir);
        render(App::blank(&ctx, tx, rx, log));
    }

    #[test]
    fn settings_save_and_reload_without_forge_do_not_panic() {
        // 0.6.8 panic: Save settings with game-dir/icons changed
        // (or Refresh all) took the forge for reload, then the
        // same frame rendered the rest of Settings via forge().
        let mut app = test_app();
        app.page = Page::Settings;
        app.settings = app.forge.as_ref().unwrap().user_config.clone();
        app.settings.user_name = "tester".to_owned();
        // Valid-enough game dir so save validation passes and
        // the icons toggle reaches reload_all.
        let game =
            std::env::temp_dir().join(format!("modforge-reload-game-{}", std::process::id()));
        std::fs::create_dir_all(game.join("Data")).expect("game Data");
        std::fs::create_dir_all(game.join("Localization")).expect("game Localization");
        std::fs::write(game.join("Data/Tables.pak"), b"").expect("Tables.pak");
        app.settings.game_dir = game.display().to_string();
        // Icons toggle alone triggers reload_all on save.
        app.settings.load_all_icons = !app.forge.as_ref().unwrap().user_config.load_all_icons;
        // Render drives the page; then simulate the click paths
        // directly (kittest click needs the translated label).
        render({
            let mut a = test_app();
            a.page = Page::Settings;
            a
        });
        app.save_settings();
        assert!(
            app.forge.is_some(),
            "reload must not take the forge (no splash lock)"
        );
        assert!(app.busy.is_some(), "reload runs as a busy job");
        // Rendering + save paths stay safe while it runs.
        app.save_current_page();
        let _ = app.game_dir_or_warn();
        render(app);
    }

    #[test]
    fn busy_clears_on_job_done_not_first_result() {
        // Combined jobs (startup auto-load) send several
        // results; busy must survive until JobDone so a second
        // job cannot start over the first.
        let mut app = test_app();
        app.busy = Some("Loading".to_owned());
        let ctx = egui::Context::default();
        let (token, _) = app
            .files
            .load_gate
            .begin(crate::pages::PageSource::BaseGame);
        app.tx
            .send(JobMsg::FilesLoaded(
                false,
                token,
                "x".to_owned(),
                Vec::new(),
                0,
                None,
            ))
            .expect("send result");
        app.poll_jobs(&ctx);
        assert!(app.busy.is_some(), "result alone must not clear busy");
        assert_eq!(
            app.files.loaded_source,
            Some(crate::pages::PageSource::BaseGame)
        );
        assert!(
            app.textures.loaded_source.is_none(),
            "Files landing must not load Textures (independent indexes)"
        );
        app.tx.send(JobMsg::JobDone).expect("send done");
        app.poll_jobs(&ctx);
        assert!(app.busy.is_none());
    }

    #[test]
    fn stale_load_token_never_lands() {
        // Same source, two loads: the older collect finishing
        // after a newer one began (or after an unload) must not
        // overwrite state or resurrect the kind.
        let mut app = test_app();
        let ctx = egui::Context::default();
        let (stale, _) = app
            .files
            .load_gate
            .begin(crate::pages::PageSource::BaseGame);
        let (current, _) = app
            .files
            .load_gate
            .begin(crate::pages::PageSource::BaseGame);
        app.tx
            .send(JobMsg::FilesLoaded(
                false,
                stale,
                "stale".to_owned(),
                Vec::new(),
                0,
                None,
            ))
            .expect("send stale");
        app.poll_jobs(&ctx);
        assert!(app.files.loaded_source.is_none(), "stale landing dropped");
        assert_eq!(app.files.source_label, "");
        // Unload invalidates the current token too.
        app.files.load_gate.invalidate();
        app.tx
            .send(JobMsg::FilesLoaded(
                false,
                current,
                "current".to_owned(),
                Vec::new(),
                0,
                None,
            ))
            .expect("send current");
        app.poll_jobs(&ctx);
        assert!(
            app.files.loaded_source.is_none(),
            "unload wins over in-flight load"
        );
        // A refused spawn restores the in-flight token.
        let (in_flight, _) = app
            .audio
            .load_gate
            .begin(crate::pages::PageSource::BaseGame);
        let (refused, previous) = app.audio.load_gate.begin(crate::pages::PageSource::Mod(0));
        app.audio.load_gate.refused(&refused, previous);
        assert!(app.audio.load_gate.accept(&in_flight));
    }

    #[test]
    fn dirty_generic_xml_clones_only_for_its_own_entry() {
        // The Generic detail is shared across kinds: dirty
        // edits for file A must clone/extract as A's edited
        // text, but file B clones as B's raw bytes — never
        // A's XML under B's inner path.
        let mut app = test_app();
        let dir = std::env::temp_dir().join(format!("modforge-dirty-clone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.xml"), "<root a=\"1\"/>").unwrap();
        std::fs::write(dir.join("b.xml"), "<root b=\"2\"/>").unwrap();
        let entry_a = modforge_core::files::IndexedFile::from_parts(
            None,
            "loose".to_owned(),
            "a.xml".to_owned(),
            13,
            Some(dir.join("a.xml")),
        );
        let entry_b = modforge_core::files::IndexedFile::from_parts(
            None,
            "loose".to_owned(),
            "b.xml".to_owned(),
            13,
            Some(dir.join("b.xml")),
        );
        app.files.detail_entry = Some(entry_a.clone());
        app.files.detail = Some(crate::pages::FileDetail {
            preview: crate::pages::FilePreview::Note("x".to_owned()),
            xml: modforge_core::files::GenericXml::parse_str("<root a=\"edited\"/>"),
            novel: Vec::new(),
            saved_text: Some("<root a=\"1\"/>".to_owned()),
            dirty: true,
            show_raw: false,
        });
        let (_, bytes_a) = app.entry_bytes(&entry_a).expect("a bytes");
        assert!(
            String::from_utf8_lossy(&bytes_a).contains("edited"),
            "own entry clones edited XML"
        );
        let (_, bytes_b) = app.entry_bytes(&entry_b).expect("b bytes");
        assert_eq!(bytes_b, b"<root b=\"2\"/>", "other entry clones raw");
        assert!(app.files.dirty(), "edits kept, not consumed by B's clone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scripts_load_applies_and_rebuilds_filter() {
        // Regression: Load scripts froze, then showed nothing —
        // the pre-load empty filtered indices were restored
        // under the same search key after the synchronous
        // reload cleared the cache mid-frame.
        let mut app = test_app();
        app.scripts.source = crate::pages::ScriptsSource::BaseGame;
        app.scripts.search = String::new();
        app.scripts.filtered_cache = Some((String::new(), Default::default()));
        let (token, _) = app
            .scripts
            .load_gate
            .begin(crate::pages::ScriptsSource::BaseGame);
        let payload = ScriptsPayload {
            token,
            scripts: vec![modforge_core::lua::LuaScript {
                inner: "Scripts/a.lua".to_owned(),
                loose: None,
                pak: None,
            }],
            entry_index: None,
            missing_refs: Vec::new(),
            known_scripts: ["scripts/a.lua".to_owned()].into_iter().collect(),
            entities: None,
        };
        app.apply_scripts_loaded(payload);
        assert!(app.scripts.loaded);
        assert!(app.scripts.filtered_cache.is_none());
        app.ensure_scripts_filtered();
        assert_eq!(
            app.scripts.filtered_cache.as_ref().map(|(_, i)| i.len()),
            Some(1),
            "filtered list must contain the loaded script"
        );
    }

    #[test]
    fn scripts_load_keeps_edits_made_while_loading() {
        let mut app = test_app();
        app.scripts.source = crate::pages::ScriptsSource::BaseGame;
        app.scripts.dirty = true;
        app.scripts.text = "edited while loading".to_owned();
        app.scripts.loading_discard_text = Some("before".to_owned());
        let (token, _) = app
            .scripts
            .load_gate
            .begin(crate::pages::ScriptsSource::BaseGame);
        app.apply_scripts_loaded(ScriptsPayload {
            token,
            scripts: Vec::new(),
            entry_index: None,
            missing_refs: Vec::new(),
            known_scripts: Default::default(),
            entities: None,
        });
        assert!(app.scripts.dirty, "edits during load must survive");
        assert_eq!(app.scripts.text, "edited while loading");
        assert!(!app.scripts.loaded);
    }

    #[test]
    fn export_completion_keeps_edits_made_during_export() {
        let mut app = test_app();
        let forge = app.forge.as_mut().expect("forge");
        forge.mods = vec![ModData::new("my_mod", "My", "", "", "1.0", "")];
        app.mark_unexported(0);
        let snapshot = app.unexported_snapshot("my_mod");
        assert!(snapshot.is_some());
        // Edit lands while the export runs: generation moves.
        app.mark_unexported(0);
        let ctx = egui::Context::default();
        app.tx
            .send(JobMsg::Exported(
                "my_mod".to_owned(),
                snapshot,
                Ok(ExportDone {
                    bumped_version: None,
                    backup_warning: None,
                }),
            ))
            .expect("send exported");
        app.poll_jobs(&ctx);
        assert!(
            app.unexported.contains_key("my_mod"),
            "edits during export must stay unexported"
        );
        // No edit since the snapshot: completion clears.
        let snapshot = app.unexported_snapshot("my_mod");
        app.tx
            .send(JobMsg::Exported(
                "my_mod".to_owned(),
                snapshot,
                Ok(ExportDone {
                    bumped_version: None,
                    backup_warning: None,
                }),
            ))
            .expect("send exported");
        app.poll_jobs(&ctx);
        assert!(!app.unexported.contains_key("my_mod"));
    }

    #[test]
    fn rescan_preserves_unexported_mods_and_reconciles_flags() {
        let mut app = test_app();
        let forge = app.forge.as_mut().expect("forge");
        forge.mods = vec![
            ModData::new("dirty_mod", "Edited", "", "", "1.0", ""),
            ModData::new("clean_mod", "Old", "", "", "1.0", ""),
            ModData::new("new_mod", "Created in memory", "", "", "1.0", ""),
        ];
        forge.mods_loaded = true;
        app.mark_unexported(0);
        app.mark_unexported(2);
        app.unexported.insert("stranded".to_owned(), 999);
        let old = app.mod_ids();
        // Scan sees on-disk versions plus a just-installed mod;
        // the in-memory-only mod is absent.
        app.apply_mods_loaded(
            vec![
                ModData::new("dirty_mod", "On disk", "", "", "1.0", ""),
                ModData::new("clean_mod", "Fresh", "", "", "1.0", ""),
                ModData::new("installed_mod", "Installed", "", "", "1.0", ""),
            ],
            &old,
        );
        let mods = &app.forge.as_ref().expect("forge").mods;
        let name_of = |id: &str| {
            mods.iter()
                .find(|m| m.id == id)
                .map(|m| m.name.as_str())
                .unwrap_or("<missing>")
        };
        assert_eq!(name_of("dirty_mod"), "Edited", "unexported edits preserved");
        assert_eq!(name_of("clean_mod"), "Fresh", "clean mod rescanned");
        assert_eq!(name_of("new_mod"), "Created in memory", "kept despite scan");
        assert_eq!(name_of("installed_mod"), "Installed");
        assert!(app.unexported.contains_key("dirty_mod"));
        assert!(app.unexported.contains_key("new_mod"));
        assert!(
            !app.unexported.contains_key("stranded"),
            "flag for a vanished mod reconciled away"
        );
        assert!(
            app.toasts
                .iter()
                .any(|t| t.text.contains("Kept unexported edits")),
            "preservation is surfaced, not silent"
        );
    }

    #[test]
    fn mod_form_validates_before_applying() {
        let mut app = test_app();
        let forge = app.forge.as_mut().expect("forge");
        forge.mods = vec![
            ModData::new("my_mod", "My", "", "", "1.0", ""),
            ModData::new("other_mod", "Other", "", "", "1.0", ""),
        ];
        app.edit_mod = Some(0);
        app.mod_form = crate::pages::ModForm::from_mod(&app.forge.as_ref().expect("forge").mods[0]);
        // Duplicate id: export and save both refuse, stored
        // mod untouched (export used to write into other_mod).
        app.mod_form.id = "other_mod".to_owned();
        app.export_clicked(0);
        assert_eq!(app.forge.as_ref().expect("forge").mods[0].id, "my_mod");
        assert!(app.modal.is_none(), "no export preview on duplicate id");
        assert!(!app.save_mod(0));
        assert_eq!(app.forge.as_ref().expect("forge").mods[0].id, "my_mod");
        // Invalid supported version: save refuses pre-apply.
        app.mod_form.id = "my_mod".to_owned();
        app.mod_form.supported = vec!["bogus".to_owned()];
        assert!(!app.save_mod(0));
        assert!(
            app.forge.as_ref().expect("forge").mods[0]
                .supports_game_versions
                .is_empty(),
            "rejected form must not mutate the stored mod"
        );
        // No game dir: save refuses pre-apply too.
        app.mod_form.supported = Vec::new();
        app.mod_form.name = "Renamed".to_owned();
        assert!(!app.save_mod(0));
        assert_eq!(app.forge.as_ref().expect("forge").mods[0].name, "My");
        assert!(app.mod_form_dirty(), "form stays dirty for retry");
    }

    #[test]
    fn discard_confirm_clears_dirty_only_after_success() {
        let mut app = test_app();
        // Same-target script re-open prompts instead of
        // silently discarding (no exemption).
        let dir = std::env::temp_dir().join(format!("modforge-discard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let script = dir.join("a.lua");
        std::fs::write(&script, "orig").expect("script");
        app.scripts.scripts = vec![modforge_core::lua::LuaScript {
            inner: "Scripts/a.lua".to_owned(),
            loose: Some(script),
            pak: None,
        }];
        app.scripts.selected = Some(0);
        app.scripts.text = "edited".to_owned();
        app.scripts.dirty = true;
        app.scripts_open(0);
        assert!(app.modal.is_some(), "same-target re-open must prompt");
        assert!(app.scripts.dirty && app.scripts.text == "edited");
        app.modal = None;
        app.run_confirm(ConfirmAction::DiscardPending);
        assert_eq!(app.scripts.text, "orig");
        assert!(!app.scripts.dirty);
        assert!(!app.discard_confirmed, "bypass flag reset after action");

        // Busy-refused load: dirty flag survives the confirm.
        app.materials.dirty = true;
        app.busy = Some("Loading".to_owned());
        app.pending_discard = Some(PendingDiscard::LoadMaterials(dir.clone(), "x".to_owned()));
        app.run_confirm(ConfirmAction::DiscardPending);
        assert!(
            app.materials.dirty,
            "refused spawn must not clear dirty before success"
        );
        app.busy = None;
        app.materials.dirty = false;

        // Landing load applies only for the exact dirty
        // state confirmed at spawn.
        let dirty_detail = || crate::pages::FileDetail {
            preview: crate::pages::FilePreview::Note("x".to_owned()),
            xml: modforge_core::files::GenericXml::parse_str("<root a=\"1\"/>"),
            novel: Vec::new(),
            saved_text: None,
            dirty: true,
            show_raw: false,
        };
        app.files.detail = Some(dirty_detail());
        let fingerprint = app.files.dirty_fingerprint();
        assert!(fingerprint.is_some());
        let ctx = egui::Context::default();
        let (token, _) = app
            .files
            .load_gate
            .begin(crate::pages::PageSource::BaseGame);
        app.tx
            .send(JobMsg::FilesLoaded(
                false,
                token,
                "x".to_owned(),
                Vec::new(),
                0,
                fingerprint,
            ))
            .expect("send files loaded");
        app.poll_jobs(&ctx);
        assert!(app.files.detail.is_none(), "confirmed discard applied");
        assert_eq!(
            app.files.loaded_source,
            Some(crate::pages::PageSource::BaseGame)
        );
        // A stale fingerprint (edits changed since confirm)
        // keeps the dirty detail.
        app.files.detail = Some(dirty_detail());
        let (token, _) = app
            .files
            .load_gate
            .begin(crate::pages::PageSource::BaseGame);
        app.tx
            .send(JobMsg::FilesLoaded(
                false,
                token,
                "y".to_owned(),
                Vec::new(),
                0,
                Some("detail:\0<other/>".to_owned()),
            ))
            .expect("send files loaded");
        app.poll_jobs(&ctx);
        assert!(app.files.dirty(), "changed edits kept over landing load");
        assert_eq!(app.files.source_label, "x", "landing refused");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_button_edits_are_undoable() {
        // Regression: delete/comment-out/add/set-value/clear-
        // duplicates buttons mutated the cfg document without
        // checkpointing, so they never entered undo history.
        use modforge_core::cfg::CfgDocument;
        let mut app = test_app();
        let original = "a=1\nb=2\na=3\n; c=4\nd=5\nd=6\n";
        app.config_doc = Some(CfgDocument::parse(original));
        app.config_history = crate::editors::History::new(app.config_doc.clone().expect("doc set"));
        let render = |app: &App| {
            app.config_doc
                .as_ref()
                .expect("doc set")
                .lines
                .iter()
                .map(modforge_core::cfg::CfgLine::render)
                .collect::<Vec<_>>()
                .join("\n")
        };
        let before = render(&app);
        // Comment out, delete, add, set value, clear duplicates:
        // each is one forced undo step.
        assert!(app.config_edit(|doc| doc.comment_out(1)));
        assert!(app.config_edit(|doc| {
            doc.lines.remove(0);
            true
        }));
        app.config_push_line(modforge_core::cfg::CfgLine::Raw("; added".to_owned()));
        app.config_set_line_value(1, "9");
        app.config_clear_duplicates();
        assert!(app.config_history.can_undo());
        assert_ne!(render(&app), before);
        // Undo every step back to the original document.
        let mut steps = 0;
        while let Some(doc) = app.config_history.undo() {
            app.config_doc = Some(doc);
            steps += 1;
            assert!(steps <= 10, "undo loop runaway");
        }
        assert_eq!(steps, 5, "expected one step per button edit, got {steps}");
        assert_eq!(render(&app), before);
        // Redo reapplies.
        assert!(app.config_history.can_redo());
        // A no-op edit adds no step.
        let mut app = test_app();
        app.config_doc = Some(CfgDocument::parse(original));
        app.config_history = crate::editors::History::new(app.config_doc.clone().expect("doc set"));
        assert!(!app.config_edit(|doc| doc.comment_out(3)));
        app.config_set_line_value(0, "1");
        assert!(!app.config_history.can_undo());
    }

    #[test]
    fn dirty_sources_matrix_drives_quit_recovery_and_discard() {
        // Each source alone: quit guard fires, recovery dump
        // names it, and no other source leaks in. This is the
        // matrix the old has_unsaved/recovery_dirty split
        // failed (materials/files/etc. guarded quit only).
        let dirty_detail = || crate::pages::FileDetail {
            preview: crate::pages::FilePreview::Note("x".to_owned()),
            xml: modforge_core::files::GenericXml::parse_str("<root a=\"1\"/>"),
            novel: Vec::new(),
            saved_text: None,
            dirty: true,
            show_raw: false,
        };
        type MakeDirty = Box<dyn Fn(&mut App)>;
        let cases: Vec<(DirtySource, MakeDirty)> = vec![
            (
                DirtySource::Unexported,
                Box::new(|app| {
                    app.unexported.insert("my_mod".to_owned(), 1);
                }),
            ),
            (
                DirtySource::ItemEditor,
                Box::new(|app| {
                    let entry = modforge_core::data_tables::ItemEntry::by_class("Perk").unwrap();
                    app.open_item_editor(
                        ModItem::new(entry, "p1", "Tables.pak:Libs/Tables/perk.xml"),
                        None,
                    );
                    app.item_editor.as_mut().unwrap().dirty = true;
                }),
            ),
            (
                DirtySource::LangEditor,
                Box::new(|app| {
                    app.open_lang_editor_standalone("k".to_owned(), "v".to_owned());
                    app.lang_editor.as_mut().unwrap().dirty = true;
                }),
            ),
            (
                DirtySource::StormEditor,
                Box::new(|app| {
                    let mut items = Vec::new();
                    modforge_core::services::read_items_from_xml(
                        br#"<storm><rules><rule name="r"/></rules></storm>"#,
                        "x.pak:storm.xml",
                        &mut items,
                    );
                    app.open_item_editor(items.remove(0), None);
                    app.storm_editor.as_mut().unwrap().dirty = true;
                }),
            ),
            (
                DirtySource::Scripts,
                Box::new(|app| app.scripts.dirty = true),
            ),
            (
                DirtySource::Materials,
                Box::new(|app| app.materials.dirty = true),
            ),
            (
                DirtySource::Files,
                Box::new(move |app| app.files.detail = Some(dirty_detail())),
            ),
            (
                DirtySource::Textures,
                Box::new(move |app| app.textures.detail = Some(dirty_detail())),
            ),
            (DirtySource::Adb, Box::new(|app| app.adb.dirty = true)),
            (
                DirtySource::Config,
                Box::new(|app| {
                    app.config_doc = Some(modforge_core::cfg::CfgDocument::parse("a=1\n"));
                    app.config_dirty = true;
                }),
            ),
            (
                DirtySource::ModForm,
                Box::new(|app| {
                    app.forge.as_mut().unwrap().mods =
                        vec![ModData::new("my_mod", "My", "", "", "1.0", "")];
                    app.edit_mod = Some(0);
                    app.mod_form =
                        crate::pages::ModForm::from_mod(&app.forge.as_ref().unwrap().mods[0]);
                    app.mod_form.name = "Renamed".to_owned();
                }),
            ),
            (
                DirtySource::Settings,
                Box::new(|app| {
                    app.settings = app.forge.as_ref().unwrap().user_config.clone();
                    app.settings.user_name = "someone".to_owned();
                }),
            ),
        ];
        assert_eq!(cases.len(), DirtySource::ALL.len(), "matrix covers ALL");
        for (source, make_dirty) in cases {
            let mut app = test_app();
            // Settings form starts as a clone in a real session;
            // test_app's default may differ from forge config.
            app.settings = app.forge.as_ref().unwrap().user_config.clone();
            assert!(app.dirty_sources().is_empty(), "clean baseline: {source:?}");
            assert!(!app.has_unsaved());
            make_dirty(&mut app);
            let dirty = app.dirty_sources();
            assert_eq!(
                dirty.iter().collect::<Vec<_>>(),
                vec![source],
                "exactly one source"
            );
            assert!(app.has_unsaved(), "quit guard: {source:?}");
            assert_eq!(app.editors_dirty(), source.is_editor(), "{source:?}");
            let dump = app.recovery_snapshot_text();
            assert!(
                dump.contains(source.label()),
                "recovery dump names {source:?}: {dump}"
            );
            // Discard clearing touches editors only.
            app.discard_editor_sources();
            if source.is_editor() {
                assert!(app.dirty_sources().is_empty(), "editor discarded");
            } else {
                assert!(app.dirty_sources().contains(source), "kept: {source:?}");
            }
        }
    }

    #[test]
    fn remap_covers_modals_and_icon_target_verified_by_id() {
        let mut app = test_app();
        app.forge.as_mut().expect("forge").mods = vec![
            ModData::new("a_mod", "A", "", "", "1.0", ""),
            ModData::new("b_mod", "B", "", "", "1.0", ""),
            ModData::new("c_mod", "C", "", "", "1.0", ""),
        ];
        app.modal = Some(Modal::ExportPreview {
            mod_index: 2,
            body: String::new(),
        });
        app.edit_mod = Some(1);
        // Reorder + drop b_mod: modal follows c_mod, edit clears.
        let old_ids = app.mod_ids();
        app.forge.as_mut().expect("forge").mods = vec![
            ModData::new("c_mod", "C", "", "", "1.0", ""),
            ModData::new("a_mod", "A", "", "", "1.0", ""),
        ];
        app.remap_after_rescan(&old_ids);
        assert!(matches!(
            app.modal,
            Some(Modal::ExportPreview { mod_index: 0, .. })
        ));
        assert_eq!(app.edit_mod, None);
        // Target vanishes: modal closes instead of retargeting.
        let old_ids = app.mod_ids();
        app.forge.as_mut().expect("forge").mods =
            vec![ModData::new("a_mod", "A", "", "", "1.0", "")];
        app.remap_after_rescan(&old_ids);
        assert!(app.modal.is_none());

        // IconReplaced lands on the id-matched mod after a
        // reorder, and nowhere (no success state) when gone.
        app.forge.as_mut().expect("forge").mods = vec![
            ModData::new("x_mod", "X", "", "", "1.0", ""),
            ModData::new("y_mod", "Y", "", "", "1.0", ""),
        ];
        let ctx = egui::Context::default();
        app.tx
            .send(JobMsg::IconReplaced {
                mod_id: "y_mod".to_owned(),
                icon_id: "apple".to_owned(),
                result: Ok(b"DDS".to_vec()),
            })
            .expect("send icon");
        app.poll_jobs(&ctx);
        let forge = app.forge.as_ref().expect("forge");
        assert!(forge.mods[0].icons.is_empty());
        assert_eq!(forge.mods[1].icons.len(), 1);
        assert!(app.unexported.contains_key("y_mod"));
        app.tx
            .send(JobMsg::IconReplaced {
                mod_id: "gone_mod".to_owned(),
                icon_id: "apple".to_owned(),
                result: Ok(b"DDS".to_vec()),
            })
            .expect("send icon");
        app.poll_jobs(&ctx);
        assert!(!app.unexported.contains_key("gone_mod"));
        assert_eq!(
            app.forge.as_ref().expect("forge").mods[1].icons.len(),
            1,
            "gone target: nothing applied"
        );

        // Trash landing remaps indices instead of shifting them.
        app.edit_mod = Some(1);
        app.tx
            .send(JobMsg::ModTrashed {
                id: "x_mod".to_owned(),
                result: Ok(None),
            })
            .expect("send trashed");
        app.poll_jobs(&ctx);
        assert_eq!(app.mod_ids(), vec!["y_mod".to_owned()]);
        assert_eq!(app.edit_mod, Some(0), "edit follows y_mod");
    }

    #[test]
    fn every_page_renders_empty() {
        for page in Page::ALL {
            let mut app = test_app();
            app.page = page;
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || render(app)));
            assert!(result.is_ok(), "page {page:?} failed to render");
        }
    }

    fn populated_app() -> App {
        let mut app = test_app();
        let perk = modforge_core::data_tables::ItemEntry::by_class("Perk").unwrap();
        let mut m = ModData::new(
            "smoke_mod",
            "Smoke Mod ő🐾",
            "desc",
            "tester",
            "1.0",
            "2026",
        );
        m.add_item(ModItem::new(
            perk,
            "smoke_perk",
            "data.pak:Libs/Tables/perk__smoke_mod.xml",
        ));
        if let Some(forge) = &mut app.forge {
            forge.mods.push(m);
            forge.game.add_item(ModItem::new(
                perk,
                "base_perk",
                "Tables.pak:Libs/Tables/perk.xml",
            ));
        }
        // Populated ADB page: one parsed database selected.
        let db = modforge_core::adb::AnimDb::parse_str(
            "<AnimDB FragDef=\"f.xml\" TagDef=\"t.xml\"><FragmentList><Idle><Fragment Tags=\"x\"><AnimLayer><Animation name=\"idle_01\" /></AnimLayer></Fragment></Idle></FragmentList></AnimDB>",
        )
        .expect("smoke adb parses");
        app.adb.entries.push(crate::pages::AdbEntryState::new(
            modforge_core::adb::CollectedAdb {
                inner: "Animations/Mannequin/ADB/smoke.adb".to_owned(),
                source: "Animations.pak".to_owned(),
                loose: None,
                pak: None,
                size: 128,
                db,
                lossy: Vec::new(),
            },
        ));
        app.adb.selected = Some(0);
        app.adb.loaded_source = Some(crate::pages::AdbSource::BaseGame);
        app.adb.source_label = "smoke".to_owned();
        // Populated Audio page: one pak entry selected.
        app.audio
            .entries
            .push(modforge_core::audio::CollectedAudio {
                inner: "Localization/Dialog/smoke.ogg".to_owned(),
                source: "English.pak".to_owned(),
                pak: Some(PathBuf::from("English.pak")),
                loose: None,
                size: 2048,
            });
        app.audio.selected = Some(0);
        app.audio.loaded_source = Some(crate::pages::AudioSource::BaseGame);
        app.audio.source_label = "smoke".to_owned();
        // Populated Files/Textures kinds: a loose folder with
        // a real (complete) DDS selected, so the Textures
        // preview decode + texture upload render too. Unique
        // dir per call: tests run in parallel.
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("modforge-smoke-files-{}-{n}", std::process::id()));
        std::fs::create_dir_all(dir.join("Objects")).expect("smoke files dir");
        let pixels: Vec<u8> = (0..16 * 16).flat_map(|_| [200, 100, 50, 255]).collect();
        let dds = modforge_core::tex::codec::encode_dds(
            &pixels,
            16,
            16,
            modforge_core::tex::codec::Target::Bc3,
            true,
        )
        .expect("smoke dds encodes");
        std::fs::write(dir.join("Objects/smoke_dif.dds"), dds).expect("smoke dds");
        std::fs::write(dir.join("Objects/smoke.xml"), b"<database/>").expect("smoke xml");
        let (entries, skipped) = modforge_core::files::collect_file_index(&dir);
        assert_eq!(skipped, 0);
        app.files.selected = entries.iter().position(|e| e.extension() == "dds");
        app.files.entries = entries;
        app.files.loaded_source = Some(crate::pages::FilesSource::BaseGame);
        app.files.source_label = "smoke".to_owned();
        app
    }

    #[test]
    fn browser_kinds_render_populated_and_empty() {
        // Every kind in both views: populated fixture (items/
        // audio/adb rows) and empty app (Load-button states).
        for kind in BrowserKind::ALL {
            for view in [BrowserView::Specific, BrowserView::Generic] {
                let mut app = populated_app();
                app.page = Page::Browser;
                app.set_browser(kind, view);
                render(app);
                let mut app = test_app();
                app.page = Page::Browser;
                app.set_browser(kind, view);
                render(app);
            }
        }
    }

    #[test]
    fn navigate_redirects_legacy_pages_to_browser_kinds() {
        let mut app = test_app();
        for (page, kind) in [
            (Page::Items, BrowserKind::Items),
            (Page::Lang, BrowserKind::Localization),
            (Page::Audio, BrowserKind::Audio),
            (Page::Materials, BrowserKind::Materials),
            (Page::Files, BrowserKind::Files),
            (Page::Adb, BrowserKind::Adb),
            (Page::Scripts, BrowserKind::Scripts),
        ] {
            app.navigate(page);
            assert_eq!(app.page, Page::Browser, "{page:?} redirects");
            assert_eq!(app.browser.kind, kind);
            assert_eq!(app.browser.view, BrowserView::Specific);
        }
        // First visit presets the kind's type filter; after
        // that each kind's search/type/selection is its own
        // and switches restore it instead of overwriting.
        app.set_browser(BrowserKind::Scripts, BrowserView::Generic);
        assert_eq!(app.files.type_filter, "lua,ent");
        app.files.search = "quest".to_owned();
        app.files.type_filter = "lua".to_owned();
        app.set_browser(BrowserKind::Textures, BrowserView::Specific);
        // Textures has its own state/index, independent of Files.
        assert_eq!(app.textures.type_filter, "dds,dds.*");
        assert_eq!(app.textures.search, "");
        app.textures.search = "icon".to_owned();
        // Toggle changes only the view, nothing else.
        app.set_browser(BrowserKind::Textures, BrowserView::Generic);
        assert_eq!(app.textures.type_filter, "dds,dds.*");
        assert_eq!(app.textures.search, "icon");
        app.set_browser(BrowserKind::Files, BrowserView::Specific);
        assert_eq!(app.files.type_filter, "");
        assert_eq!(app.files.search, "");
        // Back to Textures/Scripts: their own state returns,
        // Files state was never modified by visiting them.
        app.set_browser(BrowserKind::Textures, BrowserView::Specific);
        assert_eq!(app.textures.search, "icon");
        app.set_browser(BrowserKind::Scripts, BrowserView::Specific);
        assert_eq!(app.files.search, "quest");
        assert_eq!(app.files.type_filter, "lua");
        // Items vs Storm: separate search/type state.
        app.set_browser(BrowserKind::Items, BrowserView::Specific);
        app.item_search = "sword".to_owned();
        app.set_browser(BrowserKind::Storm, BrowserView::Specific);
        assert!(app
            .item_type_filter
            .is_some_and(modforge_core::model::ItemEntry::is_storm));
        assert_eq!(app.item_search, "");
        app.item_search = "rain".to_owned();
        app.set_browser(BrowserKind::Items, BrowserView::Specific);
        assert!(app.item_type_filter.is_none());
        assert_eq!(app.item_search, "sword");
        app.set_browser(BrowserKind::Storm, BrowserView::Specific);
        assert_eq!(app.item_search, "rain");
        // Dirty state survives kind/view switches untouched.
        app.scripts.dirty = true;
        app.materials.dirty = true;
        app.set_browser(BrowserKind::Audio, BrowserView::Generic);
        app.set_browser(BrowserKind::Files, BrowserView::Specific);
        assert!(app.scripts.dirty && app.materials.dirty);
    }

    #[test]
    fn nav_history_covers_all_pages_in_memory() {
        let mut app = test_app();
        app.record_nav(); // initial Home
        app.navigate(Page::Mods);
        app.navigate(Page::Browser);
        app.set_browser(BrowserKind::Audio, BrowserView::Specific);
        app.navigate(Page::Settings);
        assert!(app.can_nav_back() && !app.can_nav_forward());
        app.navigate_history(-1);
        assert_eq!(
            (app.page, app.browser.kind),
            (Page::Browser, BrowserKind::Audio)
        );
        app.navigate_history(-1);
        assert_eq!(app.page, Page::Browser);
        app.navigate_history(-1);
        assert_eq!(app.page, Page::Mods);
        app.navigate_history(1);
        assert_eq!(app.page, Page::Browser);
        // New navigation truncates forward entries.
        app.navigate(Page::Config);
        assert!(!app.can_nav_forward());
        assert_eq!(app.page, Page::Config);
    }

    #[test]
    fn pages_render_populated() {
        for page in Page::ALL {
            let mut app = populated_app();
            app.page = page;
            render(app);
        }
        let mut app = populated_app();
        app.page = Page::Mods;
        app.modal = Some(Modal::Confirm {
            title: "Sure?".to_owned(),
            body: "Really sure ő🐾".to_owned(),
            action: ConfirmAction::EmptyTrash,
        });
        render(app);
    }
}
