//! App shell: sidebar navigation, toasts, modals, background jobs.
//! Palette and page set mirror the Swing version; window chrome is native
//! (the Swing custom title bar broke Wayland/macOS conventions).

use modforge_core::audio::CollectedAudio;
use modforge_core::conflicts::{ConflictPrefs, ConflictReport, ScanResult};
use modforge_core::entities::EntityDef;
use modforge_core::error::Error as CoreError;
use modforge_core::files::IndexedFile;
use modforge_core::image::KcdPrefs;
use modforge_core::language::Language;
use modforge_core::model::{ModData, ModItem};
use modforge_core::mods::Loadouts;
use modforge_core::pak::{Collected as _, MergePlan, MergeReport};
use modforge_core::relations::RelationIndex;
use modforge_core::row_anchor::ContainingFile;
use modforge_core::services::{Forge, GameData};
use modforge_core::tex::codec::Rgba;
use modforge_core::update::Release;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

use crate::jobs::{run_job_catching, JobFailure};
pub use crate::jobs::{JobMsg, JobRecovery, ScriptsPayload};
use crate::pages::{AdbEntryState, LoadToken, MaterialEntryState, PageSource, ScriptsAfterLoad};

mod modal;
mod nav;
mod shell;

use nav::splash;
use shell::system_cjk_fonts;
pub use shell::{
    apply_theme, install_fonts, launch_game_steam, open_in_browser, open_in_file_manager,
};

mod state;

pub use state::*;

/// One load the user clicked, anywhere loads are offered
/// (Settings, Browser kind Load prompts, goto Load,
/// relation Load buttons, Load all kinds, Refresh all).
/// Loads are single-flight (`App::busy`), so clicks queue
/// FIFO in `App::load_queue` instead of being refused
/// while one runs. Identity is kind + source (mod id /
/// language), so the same kind from two sources queues
/// twice and the same click twice dedupes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueuedLoad {
    GameData,
    Mods,
    Kind {
        kind: BrowserKind,
        source: PageSource,
        /// Scripts only: collect entities in the same job.
        entities: bool,
        /// Scripts only: reselect/open after landing.
        after: Option<ScriptsAfterLoad>,
        /// Scripts only: user already confirmed discarding
        /// dirty edits (the confirm modal), so the dirty
        /// guard does not ask again at start.
        discard_confirmed: bool,
    },
    Language(Language),
    /// Full-load one metadata-only mod, by id (indices
    /// move under a queued rescan; ids do not).
    ModContent {
        id: String,
        then: Option<PendingModAction>,
    },
    /// Entities for the scripts source (scripts loaded).
    Entities(PageSource),
    /// Settings Refresh all (game data + mods, one job).
    ReloadAll,
    /// Browser Load all kinds (one combined job).
    AllKinds,
    /// Settings-save startup kinds (one combined job).
    StartupKinds,
}

impl QueuedLoad {
    pub const fn kind(kind: BrowserKind, source: PageSource) -> Self {
        Self::Kind {
            kind,
            source,
            entities: false,
            after: None,
            discard_confirmed: false,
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
    /// Clone/extract write parked behind the overwrite
    /// confirm (one slot for every kind: the modal is
    /// modal, so two parked writes can never both be
    /// awaiting an answer).
    pub pending_write: Option<crate::pages::PendingFileWrite>,
    /// Model GLB export parked behind the overwrite confirm.
    pub pending_model_export: Option<crate::pages::PendingModelExport>,
    /// Encoded texture-replace plan parked behind its
    /// confirm modal (dropped on cancel, bytes and all).
    pub pending_texture_replace: Option<Box<modforge_core::tex::replace::ReplacePlan>>,
    /// Reload the Textures index once the replace job's
    /// JobDone clears busy (spawning from its result
    /// handler would be refused as busy).
    pub pending_texture_reload: bool,
    /// (done, total) of the running texture worker job.
    pub texture_job_progress: Option<(usize, usize)>,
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
    /// FIFO queue of user-clicked loads (Settings Load
    /// now/Reload, Refresh all, Load all kinds): clicks
    /// enqueue instead of being busy-refused, one load
    /// runs at a time in click order.
    pub load_queue: LoadQueue<QueuedLoad>,
    /// Mod ids whose pools are full-loading on a worker
    /// (metadata scan -> full). Browser pool kinds show
    /// Loading for these; cleared when the load lands
    /// or its job fails.
    pub mod_content_loading: std::collections::HashSet<String>,
    /// Warning toast texts already shown on this page
    /// visit: the same warning shows once per action
    /// spree, not once per click. Cleared on navigation,
    /// so leaving and returning shows it again. Errors
    /// and success/info are never deduped.
    pub seen_warnings: std::collections::HashSet<String>,
    /// Session confirmations for over-1 GiB mods: mod id
    /// -> pak bytes at confirm time. A grown/changed mod
    /// (different byte total) asks again.
    pub large_load_confirmed: std::collections::HashMap<String, u64>,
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
    /// Reverse texture-reference indexes (Textures "Used
    /// by"), built once per key (parallel extraction,
    /// cached; lookup is bucket-only).
    pub texture_refs_cache: Option<crate::pages::TextureRefsCache>,
    // editors
    pub item_editor: Option<crate::editors::ItemEditor>,
    pub lang_editor: Option<crate::editors::LangEditor>,
    pub storm_editor: Option<crate::editors::StormEditor>,
    /// Scoped single-row raw editor (one slot, like the
    /// other modal editors; opening another row replaces
    /// it behind the dirty-discard confirm).
    pub single_raw_editor: Option<crate::editors::SingleRawEditor>,
    /// Generation counter keying single-raw worker loads:
    /// a landing for a superseded open is dropped.
    pub single_raw_generation: u64,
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
    pub recipe: crate::pages::RecipeState,
    pub merge: crate::pages::MergeState,
    pub scripts: crate::pages::ScriptsState,
    pub config: crate::pages::ConfigPageCtx,
    // archive / convert / kcd
    pub archive: crate::pages::ArchiveState,
    pub kcd: KcdPrefs,
    pub kcd_log: Vec<String>,
    // loadouts / conflicts
    pub loadouts: Loadouts,
    /// Slots as loaded/last saved (`loadouts.properties`):
    /// derived dirty, like settings/mod form.
    pub loadouts_saved: Loadouts,
    /// Per-slot active list as it was before the first
    /// change since it was last applied (`mod_order.txt`
    /// written) or loaded: a slot differing from its
    /// baseline is a load-order change not yet written to
    /// the game, even if the slots themselves were saved.
    pub loadout_order_baselines: Vec<(modforge_core::mods::LoadoutSlot, Vec<String>)>,
    pub loadout_slot: modforge_core::mods::LoadoutSlot,
    pub loadout_available_sel: Option<String>,
    pub loadout_active_sel: Option<String>,
    /// Which loadout list keyboard input acts on (false =
    /// available/left, true = active/right); clicking a row
    /// focuses its list, add/remove focus the destination.
    pub loadout_focus_active: bool,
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
    /// HotPak detection result, only after the explicit
    /// Detect click in Settings (never scanned at startup);
    /// `None` = not checked yet.
    pub hotpak_found: Option<Vec<modforge_core::hotpak::HotPakInstall>>,
    /// Exported pak path to point HotPak's `Paks=` at.
    pub hotpak_pak: String,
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
            pending_write: None,
            pending_model_export: None,
            pending_texture_replace: None,
            pending_texture_reload: false,
            texture_job_progress: None,
            discard_confirmed: false,
            tx,
            rx,
            busy: None,
            pending_rescan_mods: false,
            pending_reload_all: false,
            load_queue: LoadQueue::default(),
            mod_content_loading: Default::default(),
            seen_warnings: Default::default(),
            large_load_confirmed: Default::default(),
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
            texture_refs_cache: None,
            item_editor: None,
            lang_editor: None,
            storm_editor: None,
            single_raw_editor: None,
            single_raw_generation: 0,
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
            recipe: crate::pages::RecipeState::default(),
            merge: crate::pages::MergeState::default(),
            scripts: crate::pages::ScriptsState::default(),
            config: Default::default(),
            archive: Default::default(),
            kcd: KcdPrefs::default(),
            kcd_log: Vec::new(),
            loadouts: Loadouts::new(),
            loadouts_saved: Loadouts::new(),
            loadout_order_baselines: Vec::new(),
            loadout_slot: modforge_core::mods::LoadoutSlot::Save1,
            loadout_available_sel: None,
            loadout_active_sel: None,
            loadout_focus_active: false,
            loadout_sums_cache: None,
            conflict_prefs: ConflictPrefs::default(),
            conflict_scan: None,
            conflict_report: None,
            conflict_report_gen: 0,
            conflict_text: String::new(),
            hotpak_found: None,
            hotpak_pak: String::new(),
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
        // Warning dedupe: identical warning text shows
        // once per page visit (cleared in navigate).
        // Exact-text key: a warning whose numbers/state
        // changed, or that names a different mod, differs
        // and shows. Errors/success/info untouched.
        if kind == ToastKind::Warning && !self.seen_warnings.insert(text.clone()) {
            return;
        }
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
        // New page visit: warnings may show again.
        self.seen_warnings.clear();
        self.source_page = self.page;
        self.page = page;
        self.record_nav();
        let title = self.t(page.name());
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
                self.seen_warnings.clear();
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
        self.browser.kinds[kind].list.pointed = PageSource::from_mod_index(source);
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
            PageSource::from_mod_index(source);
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

    pub fn set_scripts_pointed(&mut self, source: PageSource) {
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
    pub fn index_load_state(&self, target: FilesTarget, pointed: &PageSource) -> LoadState {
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
                // The mod scan is metadata-only: a mod's
                // items are loaded only once its pools were
                // full-loaded on demand. Base-game items
                // need the game-data load.
                let loaded = match pointed.mod_index() {
                    Some(i) => self
                        .forge
                        .as_ref()
                        .and_then(|f| f.mods.get(i))
                        .filter(|m| !m.is_metadata())
                        .map(|_| pointed.clone()),
                    None => self
                        .forge
                        .as_ref()
                        .is_some_and(|f| f.game_data_loaded)
                        .then_some(PageSource::BaseGame),
                };
                let loading = (self.mod_is_loading(pointed.mod_index())
                    || (self.game_gate.is_loading() && pointed.mod_index().is_none()))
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
                let loading = (self.mod_is_loading(pointed.mod_index())
                    || self
                        .lang_gate
                        .loading_source()
                        .is_some_and(|lang| *lang == choice))
                .then(|| pointed.clone());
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
                modforge_core::files::TEXTURES_TYPE_FILTER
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
            let body = self.unsaved_confirm_body(true);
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
        out.set(
            DirtySource::SingleRawEditor,
            self.single_raw_editor.as_ref().is_some_and(|e| e.dirty),
        );
        out.set(DirtySource::Scripts, self.scripts.dirty);
        out.set(DirtySource::Materials, self.materials.dirty);
        out.set(DirtySource::Files, self.files.dirty());
        out.set(DirtySource::Textures, self.textures.dirty());
        out.set(DirtySource::Adb, self.adb.dirty);
        out.set(DirtySource::Config, self.config.dirty);
        out.set(DirtySource::ModForm, self.mod_form_dirty());
        out.set(DirtySource::Settings, self.settings_dirty());
        out.set(DirtySource::Loadouts, self.loadouts_dirty());
        out
    }

    pub fn editors_dirty(&self) -> bool {
        self.dirty_sources().any_editor()
    }

    /// The exact reason closing is blocked, one line per
    /// dirty source (loadouts: one per dirty slot), each
    /// naming its page and the specific thing unsaved:
    /// mod, item, file, cfg, slot + which of Save/Apply is
    /// outstanding. Single home for the wording: the quit
    /// popup lists these lines and the recovery snapshot
    /// header/sections reuse them verbatim, so the two can
    /// never disagree about why. Empty when clean. Derived
    /// from `dirty_sources`, so a new source guarded there
    /// must add its line here (the dirty-matrix test fails
    /// until it does).
    pub fn dirty_reasons(&self) -> Vec<(DirtySource, String)> {
        // Cap long identity lists; the count stays exact.
        fn capped(items: &[String]) -> String {
            const MAX: usize = 5;
            let mut out = items[..items.len().min(MAX)].join(", ");
            if items.len() > MAX {
                let _ = write!(out, ", +{} more", items.len() - MAX);
            }
            out
        }
        let page = |p: Page| self.t(p.name());
        let browser = |kind: BrowserKind| {
            format!(
                "{} / {}",
                self.t(Page::Browser.name()),
                self.t(kind.title_key())
            )
        };
        let mod_label = |index: Option<usize>| -> String {
            match index.and_then(|i| self.forge.as_ref().and_then(|f| f.mods.get(i))) {
                Some(m) if m.name != m.id => format!("target mod '{}' ({})", m.id, m.name),
                Some(m) => format!("target mod '{}'", m.id),
                None => "no target mod chosen yet".to_owned(),
            }
        };
        let mut out: Vec<(DirtySource, String)> = Vec::new();
        for source in self.dirty_sources().iter() {
            match source {
                DirtySource::Unexported => {
                    let mut ids: Vec<String> =
                        self.unexported.keys().map(|id| format!("'{id}'")).collect();
                    ids.sort_unstable();
                    out.push((
                        source,
                        format!(
                            "{}: edits not exported to disk for mod(s) {}",
                            page(Page::Mods),
                            capped(&ids)
                        ),
                    ));
                }
                DirtySource::ItemEditor => {
                    if let Some(editor) = &self.item_editor {
                        out.push((
                            source,
                            format!(
                                "{}: {} '{}' ({})",
                                page(Page::ItemEdit),
                                editor.item.entry.class,
                                editor.item.id,
                                mod_label(editor.target_mod)
                            ),
                        ));
                    }
                }
                DirtySource::LangEditor => {
                    if let Some(editor) = &self.lang_editor {
                        let keys: Vec<String> = editor
                            .entries
                            .iter()
                            .map(|e| format!("'{}'", e.key))
                            .collect();
                        out.push((
                            source,
                            format!(
                                "{}: {} entr{} ({}, {}): {}",
                                page(Page::LangEdit),
                                keys.len(),
                                if keys.len() == 1 { "y" } else { "ies" },
                                editor.language.name(),
                                mod_label(editor.target_mod),
                                capped(&keys)
                            ),
                        ));
                    }
                }
                DirtySource::StormEditor => {
                    if let Some(editor) = &self.storm_editor {
                        out.push((
                            source,
                            format!(
                                "{}: STORM '{}' ({})",
                                page(Page::Storm),
                                editor.item.id,
                                mod_label(editor.target_mod)
                            ),
                        ));
                    }
                }
                DirtySource::SingleRawEditor => {
                    if let Some(editor) = &self.single_raw_editor {
                        out.push((
                            source,
                            format!(
                                "{}: {} ({})",
                                page(Page::SingleRaw),
                                editor.identity_label(),
                                editor.containing_label()
                            ),
                        ));
                    }
                }
                DirtySource::Scripts => {
                    let inner = self
                        .selected_index(BrowserKind::Scripts)
                        .and_then(|i| self.scripts.scripts.get(i))
                        .map_or("<unknown script>", |s| s.inner.as_str());
                    let owner = if self.scripts.mod_id.is_empty() {
                        "base game".to_owned()
                    } else {
                        format!("mod '{}'", self.scripts.mod_id)
                    };
                    out.push((
                        source,
                        format!("{}: '{inner}' ({owner})", browser(BrowserKind::Scripts)),
                    ));
                }
                DirtySource::Materials | DirtySource::Adb => {
                    let (kind, entries): (BrowserKind, Vec<String>) = match source {
                        DirtySource::Materials => (
                            BrowserKind::Materials,
                            self.materials
                                .entries
                                .iter()
                                .filter(|e| e.cached_dirty)
                                .map(|e| format!("'{}:{}'", e.collected.source, e.collected.inner))
                                .collect(),
                        ),
                        _ => (
                            BrowserKind::Adb,
                            self.adb
                                .entries
                                .iter()
                                .filter(|e| e.cached_dirty)
                                .map(|e| format!("'{}:{}'", e.collected.source, e.collected.inner))
                                .collect(),
                        ),
                    };
                    let detail = if entries.is_empty() {
                        // Flag set without a dirty entry (defensive:
                        // refresh_dirty normally keeps them in sync).
                        "unsaved edits (no dirty entry recorded)".to_owned()
                    } else {
                        format!(
                            "{} unsaved entr{}: {}",
                            entries.len(),
                            if entries.len() == 1 { "y" } else { "ies" },
                            capped(&entries)
                        )
                    };
                    out.push((source, format!("{}: {detail}", browser(kind))));
                }
                DirtySource::Files | DirtySource::Textures => {
                    let (kind, state) = match source {
                        DirtySource::Files => (BrowserKind::Files, &self.files),
                        _ => (BrowserKind::Textures, &self.textures),
                    };
                    let detail = state.detail_entry.as_ref().map_or_else(
                        || "<unknown file>".to_owned(),
                        |e| format!("'{}' ({})", e.inner, e.source),
                    );
                    out.push((source, format!("{}: {detail}", browser(kind))));
                }
                DirtySource::Config => {
                    let path = self
                        .config
                        .path
                        .as_ref()
                        .map_or_else(|| "<unknown cfg>".to_owned(), |p| p.display().to_string());
                    out.push((source, format!("{}: '{path}'", page(Page::Config))));
                }
                DirtySource::ModForm => {
                    let detail = self
                        .edit_mod
                        .and_then(|i| self.forge.as_ref().and_then(|f| f.mods.get(i)))
                        .map_or_else(
                            || "mod form differs from the saved manifest".to_owned(),
                            |m| {
                                let f = &self.mod_form;
                                let mut fields = Vec::new();
                                if f.id != m.id {
                                    fields.push("id");
                                }
                                if f.name != m.name {
                                    fields.push("name");
                                }
                                if f.author != m.author {
                                    fields.push("author");
                                }
                                if f.version != m.mod_version {
                                    fields.push("version");
                                }
                                if f.created_on != m.created_on {
                                    fields.push("created");
                                }
                                if f.description != m.description {
                                    fields.push("description");
                                }
                                if f.modifies_level != m.modifies_level {
                                    fields.push("modifies level");
                                }
                                if f.supported != m.supports_game_versions {
                                    fields.push("supported versions");
                                }
                                if f.text_error().is_some() {
                                    fields.push("manifest text (invalid XML)");
                                } else if !modforge_core::services::manifest_unknowns_equal(
                                    f.manifest_tree.as_ref(),
                                    m.manifest_tree.as_ref(),
                                ) {
                                    fields.push("manifest text");
                                }
                                format!(
                                    "mod '{}' ({}): {} changed",
                                    m.id,
                                    m.name,
                                    fields.join(", ")
                                )
                            },
                        );
                    out.push((source, format!("{}: {detail}", page(Page::ModEdit))));
                }
                DirtySource::Settings => {
                    let mut fields = Vec::new();
                    if let Some(saved) = self.forge.as_ref().map(|f| &f.user_config) {
                        if self.settings.game_dir != saved.game_dir {
                            fields.push("game dir");
                        }
                        if self.settings.user_name != saved.user_name {
                            fields.push("user name");
                        }
                        if self.settings.nexus_mods_dir != saved.nexus_mods_dir {
                            fields.push("Nexus mods dir");
                        }
                        if self.settings.language != saved.language {
                            fields.push("language");
                        }
                    }
                    let detail = if fields.is_empty() {
                        "settings form differs from the saved config (toggles)".to_owned()
                    } else {
                        format!("{} changed", fields.join(", "))
                    };
                    out.push((source, format!("{}: {detail}", page(Page::Settings))));
                }
                DirtySource::Loadouts => {
                    let before = out.len();
                    for slot in modforge_core::mods::LoadoutSlot::ALL {
                        let current = self.loadouts.get(slot);
                        let unsaved = current != self.loadouts_saved.get(slot);
                        let unapplied = self
                            .loadout_order_baselines
                            .iter()
                            .any(|(s, list)| *s == slot && current != list.as_slice());
                        if !unsaved && !unapplied {
                            continue;
                        }
                        let halves = match (unsaved, unapplied) {
                            (true, true) => "not saved (Save) and load order not applied (Apply)",
                            (true, false) => "not saved (Save)",
                            _ => "saved, but load order not applied (Apply)",
                        };
                        out.push((
                            source,
                            format!("{}: {} — {halves}", page(Page::Loadouts), slot.name()),
                        ));
                    }
                    if out.len() == before {
                        // Defensive: dirty flag without a slot
                        // half to blame must still say something.
                        out.push((
                            source,
                            format!("{}: unsaved/unapplied changes", page(Page::Loadouts)),
                        ));
                    }
                }
            }
        }
        out
    }

    /// Body of the unsaved-changes confirm: the localized
    /// discard question plus the exact `dirty_reasons`
    /// lines (editors only for the navigate-back discard,
    /// which clears nothing else).
    pub fn unsaved_confirm_body(&self, editors_only: bool) -> String {
        let mut body = self.t("ui_discard_changes_confirm");
        for (source, reason) in self.dirty_reasons() {
            if editors_only && !source.is_editor() {
                continue;
            }
            let _ = write!(body, "\n• {reason}");
        }
        body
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
                DirtySource::SingleRawEditor => self.single_raw_editor = None,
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
        // Same reason lines the quit popup lists (one home:
        // dirty_reasons), so snapshot and popup wording match.
        let reasons = self.dirty_reasons();
        let reason_for = |source: DirtySource| -> String {
            let lines: Vec<&str> = reasons
                .iter()
                .filter(|(s, _)| *s == source)
                .map(|(_, r)| r.as_str())
                .collect();
            if lines.is_empty() {
                source.name().to_owned()
            } else {
                lines.join("; ")
            }
        };
        let mut out = String::new();
        // Header from the single table: every dirty source is
        // named even where no content section follows.
        let _ = writeln!(out, "dirty sources:");
        for (_, reason) in &reasons {
            let _ = writeln!(out, "• {reason}");
        }
        out.push('\n');
        if let Some(editor) = &self.item_editor
            && editor.dirty
        {
            let _ = writeln!(
                out,
                "== {} ==\n{}\npath prefix draft: {}\n",
                reason_for(DirtySource::ItemEditor),
                editor.item.details(),
                editor.prefix_draft
            );
        }
        if let Some(editor) = &self.lang_editor
            && editor.dirty
        {
            let _ = writeln!(out, "== {} ==", reason_for(DirtySource::LangEditor));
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
                "== {} ==\n{}\n",
                reason_for(DirtySource::StormEditor),
                editor.storm().serialize()
            );
        }
        if let Some(editor) = &self.single_raw_editor
            && editor.dirty
        {
            let _ = writeln!(
                out,
                "== {} ==\n{}\n",
                reason_for(DirtySource::SingleRawEditor),
                editor.recovery_text()
            );
        }
        if self.scripts.dirty {
            let _ = writeln!(
                out,
                "== {} ==\n{}\n",
                reason_for(DirtySource::Scripts),
                self.scripts.text
            );
        }
        if self.config.dirty
            && let Some(doc) = &self.config.doc
        {
            let _ = writeln!(out, "== {} ==\n{doc}\n", reason_for(DirtySource::Config));
        }
        // Sources the old recovery dump omitted entirely.
        if dirty.contains(DirtySource::Unexported) {
            let mut ids: Vec<&str> = self.unexported.keys().map(String::as_str).collect();
            ids.sort_unstable();
            let _ = writeln!(
                out,
                "== {} ==\n{}\n",
                reason_for(DirtySource::Unexported),
                ids.join(", ")
            );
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
                let _ = writeln!(out, "== {} ==", reason_for(source));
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
                let _ = writeln!(
                    out,
                    "== {} ==\n{}\n",
                    reason_for(source),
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
                "== {} ==\nid={} name={} author={} version={} created={} modifies_level={} supported={:?}\n{}\n",
                reason_for(DirtySource::ModForm),
                f.id, f.name, f.author, f.version, f.created_on, f.modifies_level, f.supported,
                f.description
            );
            // Text mode: the buffer itself is the work
            // (invalid XML included — it exists nowhere
            // else), so the snapshot carries it verbatim.
            if let Some(buffer) = &f.text {
                let _ = writeln!(out, "-- mod.manifest text --\n{}\n", buffer.text);
            }
        }
        if dirty.contains(DirtySource::Settings) {
            let _ = writeln!(
                out,
                "== {} ==\n{}\n",
                reason_for(DirtySource::Settings),
                self.settings.to_json()
            );
        }
        if dirty.contains(DirtySource::Loadouts) {
            let _ = writeln!(out, "== {} ==", reason_for(DirtySource::Loadouts));
            for slot in modforge_core::mods::LoadoutSlot::ALL {
                let ids = self.loadouts.get(slot);
                if !ids.is_empty() {
                    let _ = writeln!(out, "{}: {}", slot.name(), ids.join(", "));
                }
            }
            out.push('\n');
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

    /// Ask to close the app: the one path behind both the
    /// window's close button and Home's Close button, so the
    /// unsaved-changes guard cannot differ between them.
    /// Clean state closes immediately; dirty state opens the
    /// same confirm (exact `dirty_reasons` lines) and only
    /// its OK reaches `CloseState::Closing` — Cancel leaves
    /// everything untouched. A modal already open blocks the
    /// request, matching the window-close handler.
    pub fn request_close(&mut self) {
        if self.close_state != CloseState::Open {
            return;
        }
        if !self.has_unsaved() {
            self.close_state = CloseState::Closing;
        } else if self.modal.is_none() {
            let title = self.t("ui_unsaved_changes_title");
            let body = self.unsaved_confirm_body(false);
            self.confirm(title, body, ConfirmAction::QuitAnyway);
        }
    }

    /// Drop state parked behind a modal (discard target, page
    /// source, overwrite write) when that modal is cancelled —
    /// otherwise a later unrelated confirm runs the stale action.
    pub fn clear_parked_pending(&mut self) {
        self.pending_discard = None;
        for (_, state) in self.browser.kinds.iter_mut() {
            state.list.pending_source = None;
        }
        self.pending_write = None;
        self.pending_model_export = None;
        self.pending_texture_replace = None;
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
            let list_vanished =
                matches!(before, PageSource::Mod(_)) && list.pointed == PageSource::BaseGame;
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
        if let Some(e) = &mut self.single_raw_editor {
            e.remap_source(&remap);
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
            Some(
                PendingDiscard::OpenItemEditor(_, source)
                | PendingDiscard::OpenSingleRawItem(_, source, _)
                | PendingDiscard::OpenSingleRawLang(_, _, _, source),
            ) => {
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
                let vanished = matches!(source, PageSource::Mod(_));
                let remapped = source.remapped(remap);
                if vanished && remapped == PageSource::BaseGame {
                    entry.selection = None;
                    entry.source = None;
                } else {
                    entry.source = Some(remapped);
                }
            }
        }
        if let Some(pending) = &mut self.browser.pending_selection {
            let vanished = matches!(pending.source, PageSource::Mod(_));
            pending.source = pending.source.clone().remapped(remap);
            if vanished && pending.source == PageSource::BaseGame {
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

    /// Queue a user-clicked load — anywhere loads are
    /// offered. While another job runs the click queues
    /// FIFO instead of being busy-refused; clicking a
    /// queued load again cancels it, clicking the running
    /// one dedupes. Starts immediately when idle. No load
    /// is ever started that the user did not click.
    pub fn enqueue_load(&mut self, load: QueuedLoad) {
        // Dirty scripts ask before queueing, exactly as the
        // direct click did; the confirm runs the reload
        // itself, outside the queue.
        if matches!(
            load,
            QueuedLoad::Kind {
                kind: BrowserKind::Scripts,
                discard_confirmed: false,
                ..
            }
        ) && self.scripts.dirty
            && self.load_queue.state(&load) == LoadQueueState::Idle
        {
            self.confirm_discard(PendingDiscard::ReloadScripts);
            return;
        }
        self.load_queue.enqueue(load);
        self.pump_load_queue();
    }

    /// Queue a scripts reload (after-save/create flows),
    /// carrying its reselect/open continuation.
    pub fn enqueue_scripts_reload(&mut self, after: Option<ScriptsAfterLoad>, entities: bool) {
        let source = self.browser.kinds[BrowserKind::Scripts]
            .list
            .pointed
            .clone();
        self.enqueue_load(QueuedLoad::Kind {
            kind: BrowserKind::Scripts,
            source,
            entities,
            after,
            discard_confirmed: false,
        });
    }

    /// Queued-load identity for full-loading mod `index`.
    pub fn mod_content_load(&self, index: usize) -> Option<QueuedLoad> {
        self.forge
            .as_ref()
            .and_then(|f| f.mods.get(index))
            .map(|m| QueuedLoad::ModContent {
                id: m.id.clone(),
                then: None,
            })
    }

    /// Queue state of a kind from any source (Settings
    /// rows, whose selector may have moved since queueing).
    pub fn kind_queue_state(&self, kind: BrowserKind) -> LoadQueueState {
        self.load_queue.state_matching(|load| {
            matches!(load, QueuedLoad::Kind { kind: k, .. } if *k == kind)
                || (kind == BrowserKind::Scripts && matches!(load, QueuedLoad::Entities(_)))
        })
    }

    /// Button label for a load: idle label, Queued… or
    /// Loading… — visible wherever it was triggered.
    pub fn queued_load_label<'a>(
        &'a self,
        load: &QueuedLoad,
        idle: &'a str,
    ) -> std::borrow::Cow<'a, str> {
        match self.load_queue.state(load) {
            LoadQueueState::Running => std::borrow::Cow::Owned(self.t("ui_load_loading")),
            LoadQueueState::Queued(_) => std::borrow::Cow::Owned(self.t("ui_load_queued")),
            LoadQueueState::Idle => std::borrow::Cow::Borrowed(idle),
        }
    }

    /// Start queued loads while idle, in click order. A
    /// load that cannot start (no game dir, dirty scripts
    /// by the time its turn came, …) toasts and the rest
    /// of the queue still runs.
    pub fn pump_load_queue(&mut self) {
        while self.busy.is_none() {
            let Some(load) = self.load_queue.take_next() else {
                return;
            };
            if self.start_queued_load(&load) {
                return;
            }
            self.load_queue.finish_running();
            let name = self.queued_load_name(&load);
            self.warn_key("ui_load_queue_failed", &[&name]);
        }
    }

    fn queued_load_name(&self, load: &QueuedLoad) -> String {
        match load {
            QueuedLoad::GameData => "Game data".to_owned(),
            QueuedLoad::Mods => "Mods".to_owned(),
            QueuedLoad::Kind { kind, .. } => self.t(kind.title_key()),
            QueuedLoad::Language(lang) => lang.display_name().to_owned(),
            QueuedLoad::ModContent { id, .. } => id.clone(),
            QueuedLoad::Entities(_) => "Entities".to_owned(),
            QueuedLoad::ReloadAll => self.t("ui_refresh_all"),
            QueuedLoad::AllKinds => "Load all kinds".to_owned(),
            QueuedLoad::StartupKinds => "Load kinds".to_owned(),
        }
    }

    /// Start one queued load now; true when a job spawned
    /// (or a confirm modal parked it, the large-mod gate).
    /// Pump only calls this while idle, so a spawned job
    /// is visible as `busy`.
    fn start_queued_load(&mut self, load: &QueuedLoad) -> bool {
        match load {
            QueuedLoad::GameData => self.load_game_data_async(),
            QueuedLoad::Mods => self.rescan_mods_announcing(true),
            QueuedLoad::Kind {
                kind: BrowserKind::Scripts,
                source,
                entities,
                after,
                discard_confirmed,
            } => {
                // Dirtied while queued: never discard edits
                // the click did not see (unless confirmed).
                if self.scripts.dirty && !discard_confirmed {
                    return false;
                }
                self.set_scripts_pointed(source.clone());
                self.scripts_reload_with(after.clone(), *entities)
            }
            QueuedLoad::Kind { kind, source, .. } => {
                self.load_kind(*kind, source) && self.busy.is_some()
            }
            QueuedLoad::Language(lang) => {
                self.load_language_async_for(*lang);
                self.busy.is_some()
            }
            QueuedLoad::ModContent { id, then } => {
                let Some(index) = self
                    .forge
                    .as_ref()
                    .and_then(|f| f.mods.iter().position(|m| &m.id == id))
                else {
                    return false;
                };
                match self.ensure_mod_loaded_async(index, then.clone()) {
                    ModLoadStart::Started => true,
                    // Already full (loaded meanwhile): run
                    // the continuation, queue continues.
                    ModLoadStart::AlreadyFull => {
                        self.load_queue.finish_running();
                        self.on_mod_content_loaded(Vec::new(), then.clone());
                        self.pump_load_queue();
                        true
                    }
                    ModLoadStart::Refused => {
                        matches!(self.modal, Some(Modal::LargeModLoad { .. }))
                    }
                }
            }
            QueuedLoad::Entities(_) => {
                self.ensure_entities_loaded();
                self.busy.is_some() || self.scripts.entities_loaded
            }
            QueuedLoad::ReloadAll => {
                self.reload_all();
                self.busy.is_some()
            }
            QueuedLoad::AllKinds => {
                self.load_all_kinds();
                self.busy.is_some() || matches!(self.modal, Some(Modal::LargeModLoad { .. }))
            }
            QueuedLoad::StartupKinds => {
                self.autoload_startup_pages();
                self.busy.is_some()
            }
        }
    }

    /// Is this mod index's pool load in flight?
    pub fn mod_is_loading(&self, index: Option<usize>) -> bool {
        index
            .and_then(|i| self.forge.as_ref().and_then(|f| f.mods.get(i)))
            .is_some_and(|m| self.mod_content_loading.contains(&m.id))
    }

    /// Settings "preview icons" (default on): list
    /// thumbnails/item icons decode only when enabled.
    pub fn preview_icons(&self) -> bool {
        self.forge
            .as_ref()
            .is_none_or(|f| f.user_config.preview_icons)
    }

    pub fn icon_loading(&self) -> modforge_core::services::IconLoading {
        modforge_core::services::IconLoading::from_bool(
            self.forge
                .as_ref()
                .is_some_and(|f| f.user_config.load_all_icons),
        )
    }

    /// Over-1 GiB metadata mods among `ids` not yet
    /// confirmed this session at their current size.
    pub fn large_mods_needing_confirm(&self, ids: &[String]) -> Vec<LargeModInfo> {
        let Some(forge) = &self.forge else {
            return Vec::new();
        };
        // Folder-source candidates gate the same way:
        // an over-1 GiB uninstalled mod must not full-load
        // on Analyze without the same explicit go-ahead.
        let folder_mods: &[ModData] = self
            .merge
            .folder_scan
            .as_ref()
            .map_or(&[], |scan| scan.mods.as_slice());
        ids.iter()
            .filter_map(|id| {
                // The active merge pool first: the same id
                // can exist installed and in the folder.
                let (first, second) = if self.merge.folder_mode {
                    (folder_mods, forge.mods.as_slice())
                } else {
                    (forge.mods.as_slice(), folder_mods)
                };
                first
                    .iter()
                    .find(|m| &m.id == id)
                    .or_else(|| second.iter().find(|m| &m.id == id))
            })
            .filter(|m| {
                m.is_metadata()
                    && m.load_bytes() > modforge_core::services::HUGE_MOD_BYTES
                    && self.large_load_confirmed.get(&m.id) != Some(&m.load_bytes())
                    && !m.allow_large_load
            })
            .map(|m| LargeModInfo {
                id: m.id.clone(),
                title: m.title().to_owned(),
                pak_bytes: m.load_bytes(),
                largest_pak: m.largest_pak.clone(),
            })
            .collect()
    }

    /// Size-guard pre-check before a full-load job: true
    /// = proceed; false = popup opened (confirm runs
    /// `action`, cancel does nothing — the triggering
    /// action never proceeds on an empty pool).
    pub fn gate_large_load(&mut self, ids: &[String], action: LargeLoadAction) -> bool {
        let large = self.large_mods_needing_confirm(ids);
        if large.is_empty() {
            return true;
        }
        let mut body = String::new();
        for LargeModInfo {
            id,
            title,
            pak_bytes,
            largest_pak: largest,
        } in &large
        {
            use std::fmt::Write as _;
            let _ = writeln!(
                body,
                "'{title}' ({id}) has {} of pak files{}.",
                modforge_core::services::format_bytes(*pak_bytes),
                largest.as_ref().map_or_else(String::new, |(name, size)| {
                    format!(
                        ", largest {name} at {}",
                        modforge_core::services::format_bytes(*size)
                    )
                })
            );
        }
        body.push_str(
            "\nLoading a mod holds its pak and loose content in RAM. Over 1.00 GiB needs your explicit go-ahead; cancelling leaves the mod unloaded (metadata only).",
        );
        self.modal = Some(Modal::LargeModLoad {
            body,
            mods: large
                .into_iter()
                .map(|info| (info.id, info.pak_bytes))
                .collect(),
            action,
        });
        false
    }

    /// Popup confirmed: remember per mod+size for the
    /// session, mark the mods allowed, run the action.
    pub fn confirm_large_load(&mut self, mods: &[(String, u64)], action: LargeLoadAction) {
        for (id, load_bytes) in mods {
            self.large_load_confirmed.insert(id.clone(), *load_bytes);
        }
        if let Some(forge) = &mut self.forge {
            for m in &mut forge.mods {
                if mods
                    .iter()
                    .any(|(id, bytes)| id == &m.id && *bytes == m.load_bytes())
                {
                    m.allow_large_load = true;
                }
            }
        }
        if let Some(scan) = &mut self.merge.folder_scan {
            for m in &mut scan.mods {
                if mods
                    .iter()
                    .any(|(id, bytes)| id == &m.id && *bytes == m.load_bytes())
                {
                    m.allow_large_load = true;
                }
            }
        }
        // The confirmed load may be the queue's running
        // slot parked on this modal: free it, then queue
        // the load so it starts (or waits its turn).
        let load = match action {
            LargeLoadAction::EnsureMod { index, then } => self
                .forge
                .as_ref()
                .and_then(|f| f.mods.get(index))
                .map(|m| QueuedLoad::ModContent {
                    id: m.id.clone(),
                    then,
                }),
            LargeLoadAction::MergeAnalyze => {
                self.merge_mods_analyze();
                None
            }
            LargeLoadAction::LoadAllKinds => Some(QueuedLoad::AllKinds),
            LargeLoadAction::LoadOnly { index } => self.mod_content_load(index),
        };
        if let Some(load) = load {
            if self.load_queue.running_is(|running| running == &load) {
                self.load_queue.finish_running();
            }
            self.enqueue_load(load);
        }
    }

    /// Full-load one metadata-only mod on a worker (the
    /// deliberate Load / export / open-editor trigger);
    /// `then` runs when it lands. The clone sent carries
    /// in-memory manifest/config edits, which
    /// `ensure_content_loaded` preserves over disk.
    pub fn ensure_mod_loaded_async(
        &mut self,
        index: usize,
        then: Option<PendingModAction>,
    ) -> ModLoadStart {
        let Some(m) = self.forge.as_ref().and_then(|f| f.mods.get(index)) else {
            return ModLoadStart::Refused;
        };
        if !m.is_metadata() {
            return ModLoadStart::AlreadyFull;
        }
        let id = m.id.clone();
        if !self.gate_large_load(
            std::slice::from_ref(&id),
            LargeLoadAction::EnsureMod {
                index,
                then: then.clone(),
            },
        ) {
            return ModLoadStart::Refused;
        }
        let Some(mut m) = self.forge.as_ref().and_then(|f| f.mods.get(index)).cloned() else {
            return ModLoadStart::Refused;
        };
        if self.large_load_confirmed.get(&m.id) == Some(&m.load_bytes()) {
            m.allow_large_load = true;
        }
        let icon_loading = self.icon_loading();
        self.mod_content_loading.insert(id.clone());
        let spawned = self.spawn_job("ui_loading", move |tx| {
            m.ensure_content_loaded(icon_loading);
            let _ = tx.send(JobMsg::ModContentLoaded {
                loaded: vec![m],
                then,
            });
        });
        if spawned {
            ModLoadStart::Started
        } else {
            self.mod_content_loading.remove(&id);
            ModLoadStart::Refused
        }
    }

    /// Synchronous full load for pool mutations at a
    /// deliberate click (add-to-mod, editor save, raw-save
    /// refresh): an async continuation for every mutation
    /// shape would be disproportionate, and mutating a
    /// metadata pool into an authoritative partial pool
    /// is the loss this prevents. No-op when already full.
    /// False = not loaded (over-limit popup opened, or
    /// folder gone): the caller must not mutate.
    pub fn ensure_mod_loaded_sync(&mut self, index: usize) -> bool {
        let Some(m) = self.forge.as_ref().and_then(|f| f.mods.get(index)) else {
            return false;
        };
        if !m.is_metadata() {
            return true;
        }
        let id = m.id.clone();
        if !self.gate_large_load(
            std::slice::from_ref(&id),
            LargeLoadAction::LoadOnly { index },
        ) {
            return false;
        }
        let confirmed = self.large_load_confirmed.get(&id).copied();
        let icon_loading = self.icon_loading();
        let mut warnings = Vec::new();
        let loaded = self
            .forge
            .as_mut()
            .and_then(|f| f.mods.get_mut(index))
            .is_some_and(|m| {
                if confirmed == Some(m.load_bytes()) {
                    m.allow_large_load = true;
                }
                let before = m.load_warnings.len();
                m.ensure_content_loaded(icon_loading);
                warnings = m.load_warnings[before..].to_vec();
                !m.is_metadata()
            });
        for warning in warnings {
            self.warn(warning);
        }
        if loaded {
            self.invalidate_pool_caches();
        }
        loaded
    }

    /// Caches keyed on pool contents (items, localization,
    /// icons, relations) after a pool load/mutation swap.
    pub fn invalidate_pool_caches(&mut self) {
        self.items_generation = self.items_generation.wrapping_add(1);
        self.icon_cache.clear();
        self.filter_cache = None;
        self.bundle_cache = None;
        self.direct_bundle_cache = None;
        self.relation_cache = None;
        self.relation_pending = None;
        self.detail_cache = None;
        self.lang_cache = None;
        self.lang_filtered = None;
    }

    /// Swap worker-full-loaded mods in by id. A slot that
    /// is no longer metadata (loaded or mutated meanwhile)
    /// keeps its in-memory version — the worker clone
    /// must never clobber newer work.
    pub fn apply_mod_content_loaded(&mut self, loaded: Vec<ModData>) {
        let mut warnings = Vec::new();
        if let Some(forge) = &mut self.forge {
            for m in loaded {
                self.mod_content_loading.remove(&m.id);
                if let Some(slot) = forge.mods.iter_mut().find(|x| x.id == m.id)
                    && slot.is_metadata()
                {
                    warnings.extend(
                        m.load_warnings
                            .iter()
                            .filter(|w| !slot.load_warnings.contains(w))
                            .cloned(),
                    );
                    *slot = m;
                }
            }
        }
        for warning in warnings {
            self.warn(warning);
        }
        self.invalidate_pool_caches();
    }

    fn on_mod_content_loaded(&mut self, loaded: Vec<ModData>, then: Option<PendingModAction>) {
        self.apply_mod_content_loaded(loaded);
        // Manifest text typed invalid while the load ran
        // blocks the pending export like Save does: the
        // form holds the last valid parse, and previewing
        // an export of that would silently drop the text.
        let pending_id = match &then {
            Some(PendingModAction::Export(id) | PendingModAction::ExportAs(id)) => Some(id),
            None => None,
        };
        let form_is_pending = pending_id.is_some_and(|id| {
            self.edit_mod.is_some_and(|index| {
                self.forge
                    .as_ref()
                    .and_then(|f| f.mods.get(index))
                    .is_some_and(|m| &m.id == id)
            })
        });
        if form_is_pending && let Some(error) = self.mod_form.text_error().map(str::to_owned) {
            self.error(error);
            return;
        }
        match then {
            Some(PendingModAction::Export(id)) => {
                if let Some(index) = self.mod_index_by_id(&id) {
                    // Form edits made while loading still
                    // belong to this export.
                    if self.edit_mod == Some(index) && self.mod_form_dirty() {
                        self.apply_mod_form(index);
                        self.mark_unexported(index);
                    }
                    self.export_preview(index);
                }
            }
            Some(PendingModAction::ExportAs(id)) => {
                if let Some(index) = self.mod_index_by_id(&id) {
                    if self.edit_mod == Some(index) && self.mod_form_dirty() {
                        self.apply_mod_form(index);
                        self.mark_unexported(index);
                    }
                    self.export_as_preview(index);
                }
            }
            None => {}
        }
    }

    pub fn mod_index_by_id(&self, id: &str) -> Option<usize> {
        self.forge
            .as_ref()
            .and_then(|f| f.mods.iter().position(|m| m.id == id))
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
        self.loadouts_saved = self.loadouts.clone();
        self.loadout_order_baselines.clear();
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

    /// Apply the PTF fix offer from the check modal: re-plan
    /// on the worker (the folder may have changed since the
    /// check), back originals up, report applied/skipped in
    /// a follow-up modal. Same core as `--fix-ptf --apply`.
    pub(super) fn apply_ptf_fix_offer(&mut self, folder: PathBuf) {
        let config_dir = modforge_core::paths::config_dir();
        self.spawn_job("ui_loading", move |tx| {
            let body = (|| -> Result<String, String> {
                let plan =
                    modforge_core::ptf_fix::plan_ptf_fix(&folder).map_err(|e| e.to_string())?;
                if plan.is_empty() {
                    return Ok("Nothing fixable anymore.".to_owned());
                }
                let backup = modforge_core::ptf_fix::backup_dir_for(&config_dir, &folder);
                let outcome = modforge_core::ptf_fix::apply_ptf_fix(&folder, &plan, &backup)
                    .map_err(|e| e.to_string())?;
                let mut lines: Vec<String> =
                    outcome.applied.iter().map(|l| format!("did {l}")).collect();
                lines.extend(outcome.skipped.iter().cloned());
                lines.push(format!("Originals backed up in {}", backup.display()));
                lines.push("Run Check mod folder again to verify.".to_owned());
                Ok(lines.join("\n"))
            })()
            .unwrap_or_else(|e| format!("Fix failed: {e}"));
            let _ = tx.send(JobMsg::ModCheckDone("PTF fix".to_owned(), body, None));
        });
    }

    /// Apply the PTF conversion offer from the check modal:
    /// re-plan on the worker with the modal's removals
    /// choice, back originals up, report applied/kept-full
    /// in a follow-up modal. Same core as
    /// `--convert-ptf --apply`; delete-all tables stay
    /// whole under either removals choice.
    pub(super) fn apply_ptf_convert_offer(
        &mut self,
        folder: PathBuf,
        game_dir: String,
        drop_removals: bool,
    ) {
        let config_dir = modforge_core::paths::config_dir();
        self.spawn_job("ui_loading", move |tx| {
            let body = (|| -> Result<String, String> {
                use modforge_core::ptf_convert::{RemovalPolicy, TableAction};
                let removals = if drop_removals {
                    RemovalPolicy::DropRemovals
                } else {
                    RemovalPolicy::KeepFull
                };
                let plan = modforge_core::ptf_convert::plan_convert_ptf(
                    &folder,
                    Path::new(&game_dir),
                    removals,
                )
                .map_err(|e| e.to_string())?;
                let mut lines = plan.describe_lines();
                if !plan.has_work() {
                    lines.push("Nothing to convert.".to_owned());
                    return Ok(lines.join("\n"));
                }
                let backup = modforge_core::ptf_fix::backup_dir_for_kind(
                    &config_dir,
                    &folder,
                    "ptf-convert",
                );
                let outcome =
                    modforge_core::ptf_convert::apply_convert_ptf(&folder, &plan, &backup)
                        .map_err(|e| e.to_string())?;
                lines.extend(outcome.applied.iter().map(|l| format!("did {l}")));
                lines.extend(
                    plan.tables
                        .iter()
                        .filter(|t| matches!(t.action, TableAction::KeepFull { .. }))
                        .map(modforge_core::ptf_convert::TableConversion::describe),
                );
                lines.extend(outcome.warnings.iter().map(|w| format!("warning: {w}")));
                lines.push(outcome.validation);
                lines.push(format!("Originals backed up in {}", backup.display()));
                lines.push("Run Check mod folder again to verify.".to_owned());
                Ok(lines.join("\n"))
            })()
            .unwrap_or_else(|e| format!("Conversion failed: {e}"));
            let _ = tx.send(JobMsg::ModCheckDone(
                "PTF conversion".to_owned(),
                body,
                None,
            ));
        });
    }

    fn poll_jobs(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            // Busy clears on JobDone/Failed, not on the first
            // result message: combined jobs send several.
            match msg {
                JobMsg::ForgeReady(forge) => self.on_forge_ready(*forge, ctx),
                JobMsg::SystemFonts(fonts) => install_fonts(ctx, fonts),
                JobMsg::GameDataLoaded(token, data, announce) => {
                    self.on_game_data_loaded(&token, *data, announce);
                }
                JobMsg::ModelExportDone(result, blender) => {
                    self.on_model_export_done(result, blender);
                }
                JobMsg::FileWritten(Ok(msg)) => self.success(msg),
                JobMsg::FileWritten(Err(msg)) => self.error(msg),
                JobMsg::RelationCacheLoaded(generation, source, pool, index) => {
                    self.on_relation_cache_loaded(generation, source, pool, index);
                }
                JobMsg::ModsLoaded(token, mods, old, announce) => {
                    self.on_mods_loaded(&token, mods, &old, announce);
                }
                JobMsg::ReloadedAll(game_token, mods_token, data, mods, old) => {
                    self.on_reloaded_all(&game_token, &mods_token, *data, mods, &old);
                }
                JobMsg::LanguageLoaded(token, map) => self.on_language_loaded(&token, map),
                JobMsg::ScriptsLoaded(payload) => self.apply_scripts_loaded(*payload),
                JobMsg::EntitiesLoaded(token, entities) => self.on_entities_loaded(token, entities),
                JobMsg::JobDone => {
                    self.busy = None;
                    self.texture_job_progress = None;
                    // A merge build that landed just before
                    // this JobDone queued its export here:
                    // the busy slot it needed is free now.
                    self.start_pending_merge_export();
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
                JobMsg::ModTrashed { id, result } => self.on_mod_trashed(&id, result),
                JobMsg::ModRestored(result) => self.on_mod_restored(result),
                JobMsg::Installed(placed, errors) => self.on_mods_installed(&placed, &errors),
                JobMsg::Exported(name, snapshot, outcome, pending) => {
                    self.on_exported(&name, snapshot, outcome, pending);
                }
                JobMsg::ExportedAs(name, dest, outcome) => {
                    self.on_exported_as(&name, &dest, outcome);
                }
                JobMsg::ConflictScan(scan) => self.on_conflict_scan(scan),
                JobMsg::ArchiveDone(result) => {
                    let (title, body) = match result {
                        Ok(text) => (self.t("ui_archive_done_title"), text),
                        Err(e) => (self.t("ui_archive_error_title"), e.to_string()),
                    };
                    self.show_message_modal(title, body);
                }
                JobMsg::ModCheckDone(title, body, offer) => {
                    if self.modal.is_some() {
                        self.success(format!("{title}: {body}"));
                    } else {
                        self.modal = Some(Modal::ModCheck {
                            title,
                            body,
                            offer,
                            action: ModCheckAction::None,
                        });
                    }
                }
                JobMsg::ModContentLoaded { loaded, then } => {
                    self.on_mod_content_loaded(loaded, then);
                }
                JobMsg::MergeFolderExported {
                    folder_mode,
                    id,
                    dest,
                    ids,
                    choices_rev,
                    result,
                } => {
                    self.on_merge_folder_exported(
                        folder_mode,
                        &id,
                        &dest,
                        &ids,
                        choices_rev,
                        result,
                    );
                }
                JobMsg::MergeValidated {
                    folder_mode,
                    ids,
                    choices_rev,
                    mod_id,
                    kind,
                    cancelled,
                    result,
                } => {
                    self.on_merge_validated(
                        folder_mode,
                        ids,
                        choices_rev,
                        mod_id,
                        kind,
                        cancelled,
                        result,
                    );
                }
                JobMsg::ModMergePlan {
                    folder_mode,
                    loaded,
                    ids,
                    kind,
                    choices_rev,
                    options,
                    plan,
                } => {
                    self.on_mod_merge_plan(
                        folder_mode,
                        loaded,
                        ids,
                        kind,
                        choices_rev,
                        options,
                        plan.map(|plan| *plan),
                    );
                }
                JobMsg::MergeBuilt {
                    folder_mode,
                    ids,
                    kind,
                    choices_rev,
                    options,
                    meta,
                    output_root,
                    game_dir,
                    result,
                } => {
                    self.on_merge_built(
                        folder_mode,
                        ids,
                        kind,
                        choices_rev,
                        options,
                        meta,
                        output_root,
                        game_dir,
                        result,
                    );
                }
                JobMsg::MergeFolderScanned {
                    root,
                    masks,
                    result,
                } => {
                    self.on_merge_folder_scanned(&root, &masks, result);
                }
                JobMsg::MergePlanDone(result) => self.on_merge_plan_done(result),
                JobMsg::MergeDone(dest, result) => self.on_merge_done(&dest, result),
                JobMsg::MergeSourcesFound(files) => self.merge_add_sources(files),
                JobMsg::AudioLoaded(token, label, entries, skipped) => {
                    self.on_audio_loaded(token, label, entries, skipped);
                }
                JobMsg::AudioWaveform(location, peaks, duration) => {
                    self.on_audio_waveform(location, peaks, duration);
                }
                JobMsg::AudioDurations(generation, results) => {
                    self.on_audio_durations(generation, results);
                }
                JobMsg::FileDetailLoaded(target, location, detail) => {
                    let state = self.files_state_mut(target);
                    if state.detail_pending.as_deref() == Some(location.as_str()) {
                        state.detail_pending = None;
                        state.detail = Some(*detail);
                    }
                }
                JobMsg::RowRawResolved(key, containing) => {
                    self.on_row_raw_resolved(&key, containing);
                }
                JobMsg::SingleRawLoaded(generation, result) => {
                    self.on_single_raw_loaded(generation, result);
                }
                JobMsg::TexturePreviewLoaded(location, result) => {
                    self.on_texture_preview_loaded(ctx, location, result);
                }
                JobMsg::TextureThumbLoaded(location, rgba) => {
                    self.browser.texture_thumb_pending.remove(&location);
                    let (handle, size) = match &rgba {
                        Some(rgba) => {
                            let image = egui::ColorImage::from_rgba_unmultiplied(
                                [rgba.width as usize, rgba.height as usize],
                                &rgba.pixels,
                            );
                            (
                                Some(ctx.load_texture(
                                    format!("browser-thumb-{location}"),
                                    image,
                                    egui::TextureOptions::LINEAR,
                                )),
                                rgba.pixels.len(),
                            )
                        }
                        None => (None, 64),
                    };
                    self.browser
                        .texture_thumbs
                        .insert(location, TextureThumb { handle }, size);
                }
                JobMsg::XsdSchemaLoaded(location, result) => {
                    if let Some(state) = &mut self.browser.xsd_form
                        && state.location == location
                    {
                        state.pending = false;
                        match result {
                            Ok((name, schema)) => {
                                state.schema_name = name;
                                state.schema = Some(std::sync::Arc::new(schema));
                                state.error = None;
                            }
                            Err(error) => state.error = Some(error),
                        }
                    }
                }
                JobMsg::TextureReplacePlanned(result, reload_after) => match result {
                    Ok(plan) => {
                        let body = plan.describe();
                        self.pending_texture_replace = Some(plan);
                        let title = self.t("ui_tex_replace_title");
                        self.confirm(title, body, ConfirmAction::ReplaceTexture { reload_after });
                    }
                    Err(msg) => self.error(msg),
                },
                JobMsg::TextureReplaced(result, reload_after) => match result {
                    Ok(msg) => {
                        self.success(msg);
                        if reload_after {
                            self.pending_texture_reload = true;
                        }
                    }
                    Err(msg) => self.error(msg),
                },
                JobMsg::TextureJobProgress(done, total) => {
                    self.texture_job_progress = Some((done, total));
                }
                JobMsg::TextureBulkDone(body) => {
                    let title = self.t("ui_tex_bulk_done");
                    self.show_message_modal(title, body);
                }
                JobMsg::TextureCompareLoaded(
                    location,
                    other_label,
                    current_total,
                    other_total,
                    result,
                    index,
                ) => {
                    if let Some(index) = index {
                        self.browser.texture_compare_index = Some(index);
                    }
                    if self.browser.texture_compare_pending.as_deref() == Some(location.as_str()) {
                        self.browser.texture_compare_pending = None;
                        match result {
                            Ok((mips, note)) => {
                                let (channel, mip) = self.browser.texture_preview.as_ref().map_or(
                                    (modforge_core::tex::codec::ChannelView::Rgba, 0),
                                    |p| (p.channel, p.mip),
                                );
                                let handle =
                                    mips.get(mip.min(mips.len().saturating_sub(1))).map(|rgba| {
                                        let pixels = channel.apply(&rgba.pixels);
                                        let image = egui::ColorImage::from_rgba_unmultiplied(
                                            [rgba.width as usize, rgba.height as usize],
                                            &pixels,
                                        );
                                        ctx.load_texture(
                                            format!("browser-tex-compare-{location}"),
                                            image,
                                            egui::TextureOptions::LINEAR,
                                        )
                                    });
                                self.browser.texture_compare = Some(TextureCompare {
                                    location,
                                    other_label,
                                    handle,
                                    mips,
                                    note,
                                    other_total,
                                    current_total,
                                    mode: CompareMode::SideBySide,
                                    slider: 0.5,
                                    blink_other: false,
                                    view_dirty: false,
                                });
                            }
                            Err(msg) => self.error(msg),
                        }
                    }
                }
                JobMsg::MaterialsLoaded(token, label, entries, skipped, discard) => {
                    self.on_materials_loaded(token, label, entries, skipped, discard.as_deref());
                }
                JobMsg::FilesLoaded(target, token, label, entries, skipped, discard) => {
                    self.on_files_loaded(
                        target,
                        token,
                        label,
                        entries,
                        skipped,
                        discard.as_deref(),
                    );
                }
                JobMsg::AdbLoaded(token, label, entries, skipped, discard) => {
                    self.on_adb_loaded(token, label, entries, skipped, discard.as_deref());
                }
                JobMsg::SkinPatchDone(result) => match result {
                    Ok(msg) => self.success(msg),
                    Err(e) => self.error_core(&e),
                },
                JobMsg::IconReplaced {
                    mod_id,
                    icon_id,
                    result,
                } => self.on_icon_replaced(&mod_id, &icon_id, result),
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
                JobMsg::Failed(failure) => self.on_job_failed(ctx, &failure),
                JobMsg::KcdDone(result) => self.on_kcd_done(ctx, result),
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
        if self.pending_texture_reload && self.busy.is_none() {
            self.pending_texture_reload = false;
            let source = self.browser.kinds[BrowserKind::Textures]
                .list
                .pointed
                .clone();
            self.load_files_source(FilesTarget::Textures, BrowserKind::Textures, &source);
        }
        // Load queue: the running load's job (or an
        // unrelated job queued loads waited behind) is
        // done — start the next clicked load. A parked
        // large-mod confirm still owns the running slot.
        if self.busy.is_none()
            && !matches!(
                self.modal,
                Some(
                    Modal::LargeModLoad { .. }
                        | Modal::Confirm {
                            action: ConfirmAction::DiscardPending,
                            ..
                        }
                )
            )
        {
            self.load_queue.finish_running();
            self.pump_load_queue();
        }
    }

    // ---- poll_jobs handlers, by job-message family ----
    // Each body is the former match arm verbatim; an early
    // `return` replaces the arm's `continue` (the match was
    // the whole loop body, so both skip to the next message).

    // -- Data loads --

    fn on_game_data_loaded(&mut self, token: &LoadToken<String>, data: GameData, announce: bool) {
        // Stale (unloaded / superseded while loading):
        // drop without resurrecting or toasting.
        if self.game_gate.accept(token) {
            self.apply_game_data_loaded(data);
            if announce {
                self.success_key("ui_refresh_success", &[]);
            }
        }
    }

    fn on_relation_cache_loaded(
        &mut self,
        generation: u64,
        source: Option<usize>,
        pool: Vec<(Option<usize>, usize)>,
        index: RelationIndex,
    ) {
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

    fn on_mods_loaded(
        &mut self,
        token: &LoadToken<String>,
        mods: Vec<ModData>,
        old: &[String],
        announce: bool,
    ) {
        if !self.mods_gate.accept(token) {
            return;
        }
        self.apply_mods_loaded(mods, old);
        if announce {
            let n = self.forge.as_ref().map_or(0, |f| f.mods.len());
            self.info_key("ui_mods_loaded_count", &[&n.to_string()]);
        }
    }

    fn on_reloaded_all(
        &mut self,
        game_token: &LoadToken<String>,
        mods_token: &LoadToken<String>,
        data: GameData,
        mods: Vec<ModData>,
        old: &[String],
    ) {
        // Each half gated separately: unloading game
        // data mid-reload drops only that half.
        let game_current = self.game_gate.accept(game_token);
        let mods_current = self.mods_gate.accept(mods_token);
        if game_current {
            self.apply_game_data_loaded(data);
        }
        if mods_current {
            self.apply_mods_loaded(mods, old);
        }
        if game_current || mods_current {
            if let Some(forge) = &self.forge {
                self.set_lang_choice(forge.user_config.language);
            }
            self.success_key("ui_refresh_success", &[]);
        }
    }

    fn on_language_loaded(
        &mut self,
        token: &LoadToken<Language>,
        map: Option<indexmap::IndexMap<String, String>>,
    ) {
        let current = self.lang_gate.accept(token);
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

    fn on_entities_loaded(&mut self, token: LoadToken<PageSource>, entities: Vec<EntityDef>) {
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
                    entities.iter().position(
                        |e| matches!(sel, SelectionId::Entity { inner } if inner == &e.inner),
                    )
                });
                *entity_index = found;
                if found.is_none() {
                    *entity_selection = None;
                }
            }
        }
    }

    // -- Mod lifecycle, export, conflicts, merge --

    fn on_mod_trashed(&mut self, id: &str, result: Result<Option<PathBuf>, CoreError>) {
        match result {
            Ok(target) => {
                if let Some(target) = target {
                    self.success_key("ui_mod_trashed", &[id, &target.display().to_string()]);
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
                self.unexported.remove(id);
                self.invalidate_previews();
                self.remap_after_rescan(&old_ids);
                self.navigate(Page::Mods);
            }
            Err(e) => self.error_key("ui_delete_failed", &[&e.to_string()]),
        }
    }

    fn on_mod_restored(&mut self, result: Result<PathBuf, CoreError>) {
        match result {
            Ok(target) => {
                let name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.success_key("ui_mod_restored", &[&name]);
                self.pending_rescan_mods = true;
            }
            Err(e) => self.error_key("ui_mod_restore_failed", &[&e.to_string()]),
        }
    }

    fn on_mods_installed(&mut self, placed: &[String], errors: &[String]) {
        for name in placed {
            self.success_key("ui_mod_installed", &[name]);
        }
        for e in errors {
            self.error_key("ui_mod_install_failed", &[e]);
        }
        if !placed.is_empty() {
            self.pending_rescan_mods = true;
        }
    }

    fn on_exported(
        &mut self,
        name: &str,
        snapshot: Option<u64>,
        outcome: Result<modforge_core::services::FullExportOutcome, CoreError>,
        pending: Option<crate::pages::PendingMergeCopies>,
    ) {
        self.finish_merge_job(crate::pages::MergeJobKind::Export);
        // A failed export hands the merge prefiles back so
        // the retry still copies the merged loose files.
        if pending.is_some() && self.merge.pending_copies.is_none() {
            self.merge.pending_copies = pending;
        }
        let bumped = match outcome {
            Ok(full) => {
                let bumped_version = full.bumped_version;
                let done = full.outcome;
                if !self.clear_unexported_if_unchanged(name, snapshot) {
                    self.warn(format!(
                        "{name} exported, but edits made during the export are not exported yet"
                    ));
                }
                self.success_key("ui_mod_exported", &[name]);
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
                bumped_version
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

    fn on_exported_as(
        &mut self,
        name: &str,
        dest: &Path,
        outcome: Result<modforge_core::services::ExportOutcome, CoreError>,
    ) {
        match outcome {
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
        }
    }

    fn on_conflict_scan(&mut self, scan: Box<ScanResult>) {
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

    fn on_merge_plan_done(&mut self, result: Result<Box<MergePlan>, CoreError>) {
        self.finish_merge_job(crate::pages::MergeJobKind::PakAnalyze);
        match result {
            Ok(plan) => {
                self.merge.choices.clear();
                self.merge.pak_offsets = None;
                self.merge.pak_unresolved = None;
                self.merge.plan = Some(*plan);
            }
            Err(e) => self.error_core(&e),
        }
    }

    fn on_merge_done(&mut self, dest: &Path, result: Result<MergeReport, CoreError>) {
        self.finish_merge_job(crate::pages::MergeJobKind::PakMerge);
        match result {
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
        }
    }

    // -- Browser collects and previews --

    fn on_audio_loaded(
        &mut self,
        token: LoadToken<PageSource>,
        label: String,
        entries: Vec<CollectedAudio>,
        skipped: usize,
    ) {
        if !self.audio.load_gate.accept(&token) {
            return;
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
        // Picker languages come from the load itself; a
        // chosen language the new source lacks resets to All
        // instead of filtering to a silent empty list.
        self.audio.languages = modforge_core::audio::audio_languages(&self.audio.entries);
        if self
            .audio
            .language
            .is_some_and(|lang| !self.audio.languages.contains(&lang))
        {
            self.audio.language = None;
        }
        let entries = &self.audio.entries;
        let kept = self.browser.kinds[BrowserKind::Audio]
            .list
            .reresolve(entries, |sel, e| sel.matches_file(&e.inner, &e.source));
        if !had_selection && !kept && !self.audio.entries.is_empty() {
            self.select_kind_entry(BrowserKind::Audio, 0);
        }
        self.audio.filter_cache = None;
        self.audio.reset_probe();
        self.audio.source_label = label;
        self.audio.loaded_source = Some(source);
    }

    fn on_audio_durations(
        &mut self,
        generation: u64,
        results: Vec<(usize, Option<std::time::Duration>)>,
    ) {
        if generation != self.audio.probe_generation {
            return; // stale probe (load/unload/deactivated)
        }
        let mut landed = 0usize;
        for (index, duration) in results {
            if let Some(slot) = self.audio.durations.get_mut(index) {
                *slot = duration.map_or(
                    crate::pages::DurationProbe::Unprobeable,
                    crate::pages::DurationProbe::Known,
                );
                landed += 1;
            }
            if let Some(in_flight) = self.audio.probe_in_flight.get_mut(index) {
                *in_flight = false;
            }
        }
        if landed > 0 {
            self.audio.probe_done += landed;
            self.audio.durations_version = self.audio.durations_version.wrapping_add(1);
        }
    }

    fn on_audio_waveform(
        &mut self,
        location: String,
        peaks: Vec<f32>,
        duration: Option<std::time::Duration>,
    ) {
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

    fn on_row_raw_resolved(&mut self, key: &RowRawKey, containing: ContainingFile) {
        if let Some(state) = &mut self.browser.row_raw
            && &state.key == key
        {
            state.resolution = match containing {
                ContainingFile::Found(entry) => RowRawResolution::Found(*entry),
                ContainingFile::NotOnDisk(msg) | ContainingFile::RowNotInFile(msg) => {
                    RowRawResolution::Missing(msg)
                }
            };
            state.anchor_path = None;
            state.check = None;
            state.scroll_pending = true;
        }
    }

    fn on_texture_preview_loaded(
        &mut self,
        ctx: &egui::Context,
        location: String,
        result: Result<(Vec<Rgba>, String), String>,
    ) {
        if self.browser.texture_pending.as_deref() == Some(location.as_str()) {
            self.browser.texture_pending = None;
            self.browser.texture_preview = Some(match result {
                Ok((mips, note)) => {
                    let handle = mips.first().map(|rgba| {
                        let image = egui::ColorImage::from_rgba_unmultiplied(
                            [rgba.width as usize, rgba.height as usize],
                            &rgba.pixels,
                        );
                        ctx.load_texture(
                            format!("browser-tex-{location}"),
                            image,
                            egui::TextureOptions::LINEAR,
                        )
                    });
                    TexturePreview {
                        handle,
                        mips,
                        location,
                        note,
                        channel: modforge_core::tex::codec::ChannelView::Rgba,
                        mip: 0,
                        zoom: None,
                        pan: egui::Vec2::ZERO,
                        view_dirty: false,
                        nearest: false,
                    }
                }
                Err(note) => TexturePreview::failed(location, note),
            });
        }
    }

    fn on_materials_loaded(
        &mut self,
        token: LoadToken<PageSource>,
        label: String,
        entries: Vec<MaterialEntryState>,
        skipped: usize,
        discard: Option<&str>,
    ) {
        if !self.materials.load_gate.accept(&token) {
            return;
        }
        let source = token.source;
        // Edits made while loading win over the
        // landing result (typed or raw),
        // unless they are exactly the dirty state
        // the user confirmed discarding at spawn.
        let dirty = self.materials.dirty || self.files.dirty();
        let confirmed = discard.is_some()
            && discard == self.materials.dirty_fingerprint(&self.files).as_deref();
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
            self.materials.generation = self.materials.generation.wrapping_add(1);
            if self.files.dirty() {
                // The confirmed-discarded raw
                // detail goes with the old entries.
                self.files.detail = None;
                self.files.detail_entry = None;
                self.files.detail_pending = None;
            }
        }
    }

    fn on_files_loaded(
        &mut self,
        target: FilesTarget,
        token: LoadToken<PageSource>,
        label: String,
        entries: Vec<IndexedFile>,
        skipped: usize,
        discard: Option<&str>,
    ) {
        let current = self.files_state_mut(target).load_gate.accept(&token);
        if !current {
            return;
        }
        let source = token.source;
        let (dirty, confirmed) = {
            let state = self.files_state(target);
            (
                state.dirty(),
                discard.is_some() && discard == state.dirty_fingerprint().as_deref(),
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
                state.texture_rows_cache = None;
                state.texture_total_cache = None;
                state.clone_set_cache = None;
                state.source_label = label;
                state.loaded_source = Some(source);
            };
            if target.is_textures() {
                self.browser.texture_preview = None;
                self.browser.texture_pending = None;
                self.browser.texture_compare = None;
                self.browser.texture_compare_pending = None;
            }
            // Selections reading this index follow
            // row identity across the reload.
            self.reresolve_file_selections(target);
            // If the visible Files/Textures
            // selection survived, reopen its detail.
            let visible = match self.browser.kind {
                BrowserKind::Textures => Some((BrowserKind::Textures, FilesTarget::Textures)),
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

    fn on_adb_loaded(
        &mut self,
        token: LoadToken<PageSource>,
        label: String,
        entries: Vec<AdbEntryState>,
        skipped: usize,
        discard: Option<&str>,
    ) {
        if !self.adb.load_gate.accept(&token) {
            return;
        }
        let source = token.source;
        let dirty = self.adb.dirty || self.files.dirty();
        let confirmed =
            discard.is_some() && discard == self.adb.dirty_fingerprint(&self.files).as_deref();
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
            self.adb.generation = self.adb.generation.wrapping_add(1);
            if self.files.dirty() {
                self.files.detail = None;
                self.files.detail_entry = None;
                self.files.detail_pending = None;
            }
        }
    }

    // -- Remaining job outcomes --

    fn on_icon_replaced(
        &mut self,
        mod_id: &str,
        icon_id: &str,
        result: Result<Vec<u8>, CoreError>,
    ) {
        match result {
            Ok(dds) => {
                // Verify the target by id before applying
                // or toasting success: the mod list may
                // have been rescanned/trashed mid-job.
                let found = self
                    .forge
                    .as_ref()
                    .and_then(|f| f.mods.iter().position(|m| m.id == mod_id));
                let loaded = found.is_some_and(|i| self.ensure_mod_loaded_sync(i));
                if loaded
                    && let Some(mod_index) = found
                    && let Some(m) = self.forge.as_mut().and_then(|f| f.mods.get_mut(mod_index))
                {
                    let path = modforge_core::model::ItemPath::new(
                        Some(&format!("{}.pak", m.id)),
                        &format!("Libs/UI/Textures/Icons/{}.dds", icon_id.to_lowercase()),
                    );
                    m.retain_icons(|i| i.path != path);
                    m.push_icon(modforge_core::model::Icon { data: dds, path });
                    if let Some(by_id) = self.icon_cache.get_mut(&Some(mod_index)) {
                        by_id.remove(icon_id);
                        by_id.remove(&icon_id.to_lowercase());
                    }
                    self.mark_unexported(mod_index);
                    self.success_key("ui_icon_replaced", &[icon_id]);
                } else {
                    self.error(format!(
                        "icon target mod {mod_id} is no longer loaded; icon not applied"
                    ));
                }
            }
            Err(e) => self.error_core(&e),
        }
    }

    fn on_job_failed(&mut self, ctx: &egui::Context, failure: &JobFailure) {
        if failure.clears_busy {
            self.busy = None;
            // A merge build result that landed before the
            // panic queued its export; the busy slot is
            // free, so it still starts instead of stranding.
            self.start_pending_merge_export();
            // A panicked mod-content load must not strand
            // its Loading state forever.
            self.mod_content_loading.clear();
            // Same for a panicked merge job's progress row:
            // its landing will never arrive to clear it.
            self.merge.job = None;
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

    fn on_kcd_done(&mut self, ctx: &egui::Context, result: Result<Vec<String>, Vec<String>>) {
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

    /// Swap worker-loaded game data in + invalidate caches
    /// keyed on item/localization data.
    fn apply_game_data_loaded(&mut self, data: GameData) {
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
        if self.close_state == CloseState::Open && ctx.input(|i| i.viewport().close_requested()) {
            if self.has_unsaved() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            // Same guard as Home's Close button (request_close).
            self.request_close();
        }
        // QOL shortcuts: Ctrl/Cmd+F focuses the page search, Esc goes back
        let (find, esc, save, help) = ctx.input(|i| {
            (
                i.modifiers.command && i.key_pressed(egui::Key::F),
                i.key_pressed(egui::Key::Escape),
                i.modifiers.command && i.key_pressed(egui::Key::S),
                i.key_pressed(egui::Key::F1),
            )
        });
        if help && self.modal.is_none() {
            self.modal = Some(Modal::Message {
                title: self.t("ui_shortcuts_title"),
                body: self.t("ui_shortcuts_body"),
            });
        }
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
        // Never mutate a metadata pool into a partial one.
        if !self.ensure_mod_loaded_sync(mod_index) {
            return;
        }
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
        if !self.ensure_mod_loaded_sync(mod_index) {
            return;
        }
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
