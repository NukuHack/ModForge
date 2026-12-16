//! App shell: sidebar navigation, toasts, modals, background jobs.
//! Palette and page set mirror the Swing version; window chrome is native
//! (the Swing custom title bar broke Wayland/macOS conventions).

use modforge_core::conflicts::{ConflictPrefs, ConflictReport, ScanResult};
use modforge_core::image::KcdPrefs;
use modforge_core::language::Language;
use modforge_core::model::ModItem;
use modforge_core::mods::Loadouts;
use modforge_core::services::Forge;
use modforge_core::update::Release;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

use crate::jobs::run_job_catching;
pub use crate::jobs::{ExportDone, JobMsg, JobRecovery};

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
}

impl Page {
    /// Every page, in declaration order (smoke tests render each).
    #[cfg(test)]
    pub const ALL: [Page; 18] = [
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
        ][self as usize]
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
    ExportAnyway(usize),
    InstallAnyway(Vec<PathBuf>),
    EmptyTrash,
    ClearBackups,
}

/// lives here (not in `ConfirmAction`) because it can carry a
/// whole item; cancelling the modal clears it.
pub enum PendingDiscard {
    OpenItemEditor(ModItem, Option<usize>),
    OpenLangEditorItem(ModItem),
    OpenLangEditorStandalone(String, String),
    OpenScript(usize),
    ReloadScripts,
    SwitchScriptsSource(Option<usize>),
    OpenModEdit(usize),
    OpenSettings,
    NewMod,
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
/// Cache key for localization rows: (generation, source, language,
/// type filter, search).
pub type LangCacheKey = (u64, Option<usize>, Language, LangTypeFilter, String);

/// One entry in the item navigation history: which mod (None = base
/// game), which class, which id. Stored by mod id, not index, so it
/// survives rescans and restarts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemHistoryEntry {
    pub mod_id: Option<String>,
    pub class: String,
    pub id: String,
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

pub struct App {
    pub forge: Option<Forge>,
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
    pub toasts: Vec<Toast>,
    pub modal: Option<Modal>,
    pub pending_discard: Option<PendingDiscard>,
    pub tx: Sender<JobMsg>,
    pub rx: Receiver<JobMsg>,
    pub busy: Option<String>,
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
    /// Mod ids with in-memory edits not yet exported to disk.
    pub unexported: std::collections::HashSet<String>,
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
    pub item_history: Vec<ItemHistoryEntry>,
    pub item_history_pos: Option<usize>,
    /// Lines currently in the history file (entries + pos markers).
    /// Clicks append instead of rewriting; when appended pos
    /// markers bloat the file past ~2x the entries, the next save
    /// compacts it with a full rewrite.
    pub item_history_file_lines: usize,
    /// Icon textures by (source, icon id); `None` is a cached miss, so
    /// items without art do not rescan every icon on every frame.
    pub icon_cache: std::collections::HashMap<
        Option<usize>,
        std::collections::HashMap<String, Option<egui::TextureHandle>>,
    >,
    /// Bumped whenever item data may have changed; cache keys include it
    /// so stale filter/bundle results are unrepresentable.
    pub items_generation: u64,
    pub filter_cache: Option<(FilterKey, Vec<usize>)>,
    pub bundle_cache: Option<(BundleKey, Vec<usize>)>,
    pub direct_bundle_cache: Option<(BundleKey, Vec<usize>)>,
    /// Relation index over the current pool, built once per data
    /// generation (rebuilding per selection was the item-open hitch).
    pub relation_cache: Option<crate::pages::RelationCache>,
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
    // settings form
    pub settings: crate::pages::SettingsForm,
    /// Update-check opt-out as last read/written (`None` = not read
    /// yet; settings page loads it once, toggle persists at once).
    pub update_check_enabled: Option<bool>,
    /// Cached (Trash, Backups) disk usage `(bytes, files)` for the
    /// settings page; computed on first show, refreshed after an
    /// empty/clear or via its Refresh button — never walked per frame.
    pub settings_usage: Option<((u64, usize), (u64, usize))>,
    pub audio: crate::pages::AudioState,
    pub skin: crate::pages::SkinState,
    pub merge: crate::pages::MergeState,
    pub scripts: crate::pages::ScriptsState,
    pub config_doc: Option<modforge_core::cfg::CfgDocument>,
    pub config_path: Option<PathBuf>,
    pub config_dirty: bool,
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
            log,
            recovery_refreshed: None,
            recovery_registered: false,
            page: Page::Home,
            source_page: Page::Home,
            toasts: Vec::new(),
            modal: None,
            pending_discard: None,
            tx,
            rx,
            busy: None,
            egui_ctx: Some(ctx.clone()),
            last_slow_frame_log: None,
            page_width: 1100.0,
            page_height: 760.0,
            edit_mod: None,
            unexported: Default::default(),
            close_state: CloseState::Open,
            recent: Default::default(),
            mod_search: String::new(),
            mod_form: Default::default(),
            item_source: None,
            item_type_filter: None,
            item_search: String::new(),
            selected_item: None,
            item_history: Vec::new(),
            item_history_pos: None,
            item_history_file_lines: 0,
            icon_cache: Default::default(),
            items_generation: 0,
            filter_cache: None,
            bundle_cache: None,
            direct_bundle_cache: None,
            relation_cache: None,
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
            settings: Default::default(),
            update_check_enabled: None,
            settings_usage: None,
            audio: crate::pages::AudioState::default(),
            skin: crate::pages::SkinState::default(),
            merge: crate::pages::MergeState::default(),
            scripts: crate::pages::ScriptsState::default(),
            config_doc: None,
            config_path: None,
            config_dirty: false,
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
    #[allow(
        clippy::unwrap_used,
        reason = "ui() gates on forge presence before pages render"
    )]
    pub const fn forge(&self) -> &Forge {
        self.forge.as_ref().unwrap()
    }

    #[allow(
        clippy::unwrap_used,
        reason = "ui() gates on forge presence before pages render"
    )]
    pub const fn forge_mut(&mut self) -> &mut Forge {
        self.forge.as_mut().unwrap()
    }

    pub fn t(&self, key: &str) -> String {
        self.tf(key, &[])
    }
    pub fn tf(&self, key: &str, args: &[&str]) -> String {
        match &self.forge {
            Some(f) => f.text(key, args),
            None => key.to_owned(),
        }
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
        let game_dir = self.forge().user_config.game_dir.clone();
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
            ConfirmAction::ExportAnyway(_) => "ui_game_running_export_confirm",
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
        let title = self.t(page.title_key());
        self.info_key("ui_navigate_page", &[&title]);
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

    pub fn editors_dirty(&self) -> bool {
        self.item_editor.as_ref().is_some_and(|e| e.dirty)
            || self.lang_editor.as_ref().is_some_and(|e| e.dirty)
            || self.storm_editor.as_ref().is_some_and(|e| e.dirty)
    }

    /// Anything with unsaved editor state worth a recovery dump
    /// (broader than `editors_dirty`: script and config edits too).
    fn recovery_dirty(&self) -> bool {
        self.editors_dirty() || self.scripts.dirty || self.config_dirty
    }

    /// Keep the shared recovery slot (dumped by the panic hook)
    /// in sync with dirty editors. Throttled to one rebuild per
    /// two seconds while dirty — building the snapshot clones
    /// editor text, which must not happen per frame. Clears the
    /// slot once everything is saved/discarded.
    pub fn refresh_recovery_snapshot(&mut self) {
        if !self.recovery_dirty() {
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
        use std::fmt::Write as _;
        let mut out = String::new();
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
            let _ = writeln!(out, "== config ({path}) ==\n{}\n", doc);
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
        !self.unexported.is_empty()
            || self.editors_dirty()
            || self.scripts.dirty
            || self.config_dirty
            || self.mod_form_dirty()
            || self.settings_dirty()
    }

    pub fn mark_unexported(&mut self, mod_index: usize) {
        self.items_generation = self.items_generation.wrapping_add(1);
        if let Some(id) = self
            .forge
            .as_ref()
            .and_then(|f| f.mods.get(mod_index))
            .map(|m| m.id.clone())
        {
            self.unexported.insert(id);
        }
    }

    fn mod_ids(&self) -> Vec<String> {
        self.forge
            .as_ref()
            .map(|f| f.mods.iter().map(|m| m.id.clone()).collect())
            .unwrap_or_default()
    }

    /// After the mod list is rebuilt (scan/reload), remap every stored
    /// index by mod id so state can't silently point at a different mod.
    pub fn remap_after_rescan(&mut self, old_ids: &[String]) {
        let new_ids = self.mod_ids();
        let remap = |idx: Option<usize>| -> Option<usize> {
            let id = old_ids.get(idx?)?;
            new_ids.iter().position(|n| n == id)
        };
        self.edit_mod = remap(self.edit_mod);
        self.item_source = remap(self.item_source);
        self.lang_source = remap(self.lang_source);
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
        if let Some(Modal::Confirm { action, .. }) = &mut self.modal {
            let index = match action {
                ConfirmAction::DeleteMod(i) | ConfirmAction::DeleteItem { mod_index: i, .. } => {
                    Some(i)
                }
                _ => None,
            };
            if let Some(i) = index {
                match remap(Some(*i)) {
                    Some(n) => *i = n,
                    None => self.modal = None,
                }
            }
        }
        if self.item_source.is_none() {
            self.selected_item = None;
        }
    }

    pub fn rescan_mods(&mut self) {
        self.items_generation = self.items_generation.wrapping_add(1);
        let old = self.mod_ids();
        if let Some(forge) = &mut self.forge {
            forge.scan_mods();
        }
        self.remap_after_rescan(&old);
    }

    // ── Item navigation history ──────────────────────────────────────
    // Append-only log of every item ever selected (list click or Related
    // jump), persisted in the config dir. It is never cleared: entries
    // are only dropped when their mod (or the item itself) no longer
    // exists. Mouse side buttons / Alt+arrows walk the log.

    fn item_history_path(&self) -> Option<PathBuf> {
        self.forge
            .as_ref()
            .map(|f| f.config_dir.join("item-history.txt"))
    }

    pub fn load_item_history(&mut self) {
        let Some(path) = self.item_history_path() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        // Format: entry lines `mod\tclass\tid`, with `pos\tN`
        // markers wherever the position last changed (first line in
        // files written by full rewrites, appended after entries by
        // click saves). The last pos marker wins.
        let mut pos = None;
        let mut entries = Vec::new();
        let mut lines = 0usize;
        for line in text.lines() {
            lines += 1;
            if let Some(n) = line.strip_prefix("pos\t") {
                if let Ok(n) = n.parse::<usize>() {
                    pos = Some(n);
                }
                continue;
            }
            let mut parts = line.splitn(3, '\t');
            let (Some(mod_id), Some(class), Some(id)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if class.is_empty() || id.is_empty() {
                continue;
            }
            entries.push(ItemHistoryEntry {
                mod_id: (!mod_id.is_empty()).then(|| mod_id.to_owned()),
                class: class.to_owned(),
                id: id.to_owned(),
            });
        }
        self.item_history = entries;
        self.item_history_pos = pos.filter(|&p| p < self.item_history.len());
        self.item_history_file_lines = lines;
    }

    fn history_entry_line(entry: &ItemHistoryEntry) -> String {
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        format!(
            "{}\t{}\t{}\n",
            clean(entry.mod_id.as_deref().unwrap_or("")),
            clean(&entry.class),
            clean(&entry.id)
        )
    }

    /// Full rewrite (atomic, fsynced): compaction when appended pos
    /// markers bloat the file, and the only correct save when
    /// entries were trimmed/dropped.
    fn save_item_history(&mut self) {
        let Some(path) = self.item_history_path() else {
            return;
        };
        let mut out = format!("pos\t{}\n", self.item_history_pos.unwrap_or(0));
        for e in &self.item_history {
            out.push_str(&Self::history_entry_line(e));
        }
        if modforge_core::util::write_atomic(&path, out.as_bytes()).is_ok() {
            self.item_history_file_lines = self.item_history.len() + 1;
        }
    }

    /// Click save: append the new entry (if any) plus a pos marker.
    /// Rewriting + fsyncing the whole file (up to 10k entries) on
    /// every item click was a visible hitch; an append is one small
    /// write. Falls back to a full rewrite when the file is missing
    /// or pos markers have bloated it.
    fn append_item_history(&mut self, entry: Option<&ItemHistoryEntry>) {
        use std::io::Write as _;
        let Some(path) = self.item_history_path() else {
            return;
        };
        if self.item_history_file_lines == 0
            || self.item_history_file_lines > self.item_history.len() * 2 + 1024
            || !path.exists()
        {
            self.save_item_history();
            return;
        }
        let mut out = String::new();
        if let Some(entry) = entry {
            out.push_str(&Self::history_entry_line(entry));
        }
        let _ = writeln!(out, "pos\t{}", self.item_history_pos.unwrap_or(0));
        let appended = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .and_then(|mut f| f.write_all(out.as_bytes()));
        match appended {
            Ok(()) => {
                self.item_history_file_lines += usize::from(entry.is_some()) + 1;
            }
            Err(_) => self.save_item_history(),
        }
    }

    /// Select an item and record it in the history log (consecutive
    /// duplicates collapse). All user-driven selection goes through here.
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
        self.selected_item = Some(item);
        let mut appended = false;
        let mut trimmed = false;
        if self.item_history.last() != Some(&entry) {
            self.item_history.push(entry);
            appended = true;
            // "never clear" — but bound the file at a generous 10k
            // entries so it cannot grow without limit over years.
            if self.item_history.len() > 10_000 {
                let excess = self.item_history.len() - 10_000;
                self.item_history.drain(..excess);
                trimmed = true;
            }
        }
        self.item_history_pos = Some(self.item_history.len() - 1);
        if trimmed {
            self.save_item_history();
        } else {
            // Clone the one entry: append needs &mut self.
            let appended = appended
                .then(|| self.item_history.last().cloned())
                .flatten();
            self.append_item_history(appended.as_ref());
        }
    }

    /// Walk the history log by `delta` (-1 back, +1 forward), skipping
    /// and dropping entries whose mod/item is gone.
    pub fn navigate_item_history(&mut self, delta: isize) {
        if self.item_history.is_empty() {
            return;
        }
        let mut pos = match self.item_history_pos {
            Some(p) => p as isize + delta,
            None if delta < 0 => self.item_history.len() as isize - 1,
            None => return,
        };
        let mut dropped = false;
        while pos >= 0 && (pos as usize) < self.item_history.len() {
            let entry = self.item_history[pos as usize].clone();
            match self.resolve_history_entry(&entry) {
                Ok(Some((source, item))) => {
                    self.item_source = source;
                    self.selected_item = Some(item);
                    self.item_history_pos = Some(pos as usize);
                    if dropped {
                        self.save_item_history();
                    } else {
                        self.append_item_history(None);
                    }
                    return;
                }
                Err(()) => return, // data not loaded yet; keep everything
                Ok(None) => {
                    // mod deleted or item gone: the only way an entry
                    // ever leaves the log
                    self.item_history.remove(pos as usize);
                    dropped = true;
                    if delta > 0 {
                        // next entry shifted into this slot
                        continue;
                    }
                    pos -= 1;
                }
            }
        }
        self.item_history_pos = if self.item_history.is_empty() {
            None
        } else {
            Some(pos.clamp(0, self.item_history.len() as isize - 1) as usize)
        };
        if dropped {
            self.save_item_history();
        } else {
            self.append_item_history(None);
        }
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
        self.settings = crate::pages::SettingsForm::from_config(&forge.user_config);
        let dir = &forge.config_dir;
        self.kcd = KcdPrefs::load(&dir.join("kcd-converter.properties"));
        self.loadouts = Loadouts::load(&dir.join("loadouts.properties"));
        self.conflict_prefs = ConflictPrefs::load(&dir.join("conflict-checker.properties"));
        self.conflict_text = forge.text("ui_conflicts_hint", &[]);
        self.recent = modforge_core::mods::RecentMods::load(&dir.join("recent-mods.properties"));
        let state = dir.join("update-check.properties");
        self.forge = Some(forge);
        self.load_item_history();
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
            if !matches!(
                msg,
                JobMsg::ForgeReady(_)
                    | JobMsg::SystemFonts(_)
                    | JobMsg::UpdateAvailable(_)
                    | JobMsg::Failed(_)
            ) {
                self.busy = None;
            }
            match msg {
                JobMsg::ForgeReady(forge) => self.on_forge_ready(*forge, ctx),
                JobMsg::SystemFonts(fonts) => install_fonts(ctx, fonts),
                JobMsg::Reloaded(forge) => {
                    let msg = forge.text("ui_refresh_success", &[]);
                    let old = self.mod_ids();
                    self.on_forge_ready(*forge, ctx);
                    self.remap_after_rescan(&old);
                    self.success(msg);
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
                        if let Some(forge) = &mut self.forge {
                            forge.mods.retain(|m| m.id != id);
                        }
                        self.unexported.remove(&id);
                        self.edit_mod = None;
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
                        self.rescan_mods();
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
                        self.rescan_mods();
                    }
                }
                JobMsg::Exported(name, outcome) => {
                    let bumped = match outcome {
                        Ok(done) => {
                            self.unexported.remove(&name);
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
                        if self.edit_mod.is_some() {
                            self.mod_form.version.clone_from(&version);
                        }
                        if let Some(m) = self
                            .forge
                            .as_mut()
                            .and_then(|f| f.mods.iter_mut().find(|m| m.id == name))
                        {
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
                    self.modal = Some(Modal::Message { title, body });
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
                JobMsg::AudioScanDone(dir, files) => {
                    self.audio.files = files;
                    self.audio.filter_cache = None;
                    self.audio.dir = Some(dir);
                }
                JobMsg::SkinPatchDone(result) => match result {
                    Ok(msg) => self.success(msg),
                    Err(e) => self.error_core(&e),
                },
                JobMsg::IconReplaced {
                    mod_index,
                    icon_id,
                    result,
                } => match result {
                    Ok(dds) => {
                        if let Some(m) = self.forge.as_mut().and_then(|f| f.mods.get_mut(mod_index))
                        {
                            let path = modforge_core::model::ItemPath::new(
                                Some(&format!("{}.pak", m.id)),
                                &format!("Libs/UI/Textures/Icons/{}.dds", icon_id.to_lowercase()),
                            );
                            m.icons.retain(|i| i.path != path);
                            m.icons.push(modforge_core::model::Icon { data: dds, path });
                            if let Some(by_id) = self.icon_cache.get_mut(&self.item_source) {
                                by_id.remove(&icon_id);
                                by_id.remove(&icon_id.to_lowercase());
                            }
                            self.success_key("ui_icon_replaced", &[&icon_id]);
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
            && self.has_unsaved()
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.modal.is_none() {
                let title = self.t("ui_unsaved_changes_title");
                let body = self.t("ui_discard_changes_confirm");
                self.confirm(title, body, ConfirmAction::QuitAnyway);
            }
        }
        // QOL shortcuts: Ctrl/Cmd+F focuses the page search, Esc goes back
        let (find, esc) = ctx.input(|i| {
            (
                i.modifiers.command && i.key_pressed(egui::Key::F),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if find {
            let id = match self.page {
                Page::Mods => "mod_search",
                Page::Items => "item_search",
                Page::Lang => "lang_search",
                Page::Config => "config_search",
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
        if esc && self.modal.is_none() && self.page != Page::Home {
            self.navigate_back();
        }
        // Item history: mouse side buttons (Extra1 = back, Extra2 =
        // forward) and Alt+Left/Right, on the Items page.
        if self.page == Page::Items && self.modal.is_none() {
            let (back, forward) = ctx.input(|i| {
                (
                    i.pointer.button_pressed(egui::PointerButton::Extra1)
                        || (i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft)),
                    i.pointer.button_pressed(egui::PointerButton::Extra2)
                        || (i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight)),
                )
            });
            if back {
                self.navigate_item_history(-1);
            } else if forward {
                self.navigate_item_history(1);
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

fn splash(ui: &mut egui::Ui) {
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(BG))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(220.0);
                ui.label(
                    egui::RichText::new("⚒ ModForge")
                        .size(36.0)
                        .strong()
                        .color(ACCENT),
                );
                ui.add_space(12.0);
                ui.colored_label(MUTED, "Loading game data …");
                ui.add_space(16.0);
                ui.spinner();
            });
        });
}

impl App {
    fn nav_button(&self, ui: &mut egui::Ui, page: Page) -> bool {
        let selected = self.page == page;
        ui.add(
            egui::Button::new(egui::RichText::new(self.t(page.title_key())).size(15.0))
                .fill(if selected { TITLEBAR } else { SURFACE })
                .stroke(egui::Stroke::NONE)
                .min_size(egui::vec2(ui.available_width(), 40.0)),
        )
        .clicked()
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.label(
            egui::RichText::new("ModForge")
                .size(20.0)
                .strong()
                .color(ACCENT),
        );
        ui.add_space(12.0);
        use Page::*;
        for page in [
            Home,
            Mods,
            Loadouts,
            Conflicts,
            Items,
            Lang,
            Archive,
            KcdConverter,
            Audio,
            Skin,
            Merge,
            Scripts,
            Config,
        ] {
            if self.nav_button(ui, page) {
                self.navigate(page);
            }
        }
        if let Some(busy) = &self.busy {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(egui::RichText::new(busy.as_str()).color(MUTED).size(12.0));
            });
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            if self.nav_button(ui, Settings) {
                self.open_settings();
            }
            ui.label(
                egui::RichText::new(format!("v{}", modforge_core::update::app_version()))
                    .color(MUTED)
                    .size(11.0),
            );
        });
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|t| t.born.elapsed().as_secs_f32() < 3.5);
        if self.toasts.is_empty() {
            return;
        }
        let screen = ctx.content_rect();
        let mut y = screen.bottom() - 12.0;
        for (i, toast) in self.toasts.iter().enumerate().rev() {
            let color = [TEXT, SUCCESS, WARNING, DANGER][toast.kind as usize];
            y -= 50.0;
            egui::Area::new(egui::Id::unique(("toast", i)))
                .fixed_pos(egui::pos2(screen.right() - 332.0, y))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(color)
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width(296.0);
                            ui.label(egui::RichText::new(&toast.text).color(TITLEBAR).size(13.0));
                        });
                });
        }
    }

    /// OK/Cancel (or Add/Cancel) row shared by every modal:
    /// Some(true) = confirm clicked, Some(false) = cancel.
    fn modal_buttons(&self, ui: &mut egui::Ui, ok_label: &str) -> Option<bool> {
        ui.add_space(14.0);
        let mut clicked = None;
        ui.horizontal(|ui| {
            let ok = ui.button(ok_label).clicked();
            let cancel = ui.button(self.t("ui_cancel")).clicked();
            clicked = ok.then_some(true).or_else(|| cancel.then_some(false));
        });
        clicked
    }

    /// OK/Cancel row that runs `on_ok` and reports whether the
    /// modal should close (either button).
    fn modal_action(&self, ui: &mut egui::Ui, ok_label: &str, on_ok: impl FnOnce()) -> bool {
        let clicked = self.modal_buttons(ui, ok_label);
        if clicked == Some(true) {
            on_ok();
        }
        clicked.is_some()
    }

    fn modal_scroll(
        ui: &mut egui::Ui,
        id_salt: &'static str,
        max_height: f32,
        body: impl FnOnce(&mut egui::Ui),
    ) {
        egui::ScrollArea::vertical()
            .id_salt(id_salt)
            .auto_shrink([false, false])
            .max_height(max_height)
            .show(ui, body);
    }

    /// Mod picker ComboBox for the add-to-mod modals.
    fn modal_mod_combo(&self, ui: &mut egui::Ui, id_salt: &'static str, selected: &mut usize) {
        let mods: &[modforge_core::model::ModData] =
            self.forge.as_ref().map_or(&[], |f| f.mods.as_slice());
        egui::ComboBox::from_id_salt(id_salt)
            .selected_text(mods.get(*selected).map_or("", |m| m.name.as_str()))
            .show_ui(ui, |ui| {
                for (i, m) in mods.iter().enumerate() {
                    ui.selectable_value(selected, i, &m.name);
                }
            });
    }

    fn modal_ui(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.modal.take() else {
            return;
        };
        let mut close = false;
        // Payloads move out of `modal` after the window closes;
        // cloning them on click would copy whole items/bundles.
        let mut confirmed = false;

        egui::Window::new("modal")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .frame(
                egui::Frame::new()
                    .fill(SURFACE)
                    .corner_radius(10.0)
                    .inner_margin(egui::Margin::same(18))
                    .stroke(egui::Stroke::new(1.0, MUTED)),
            )
            .show(ctx, |ui| {
                ui.set_width(460.0);
                match &mut modal {
                    Modal::Confirm {
                        title,
                        body,
                        action: _,
                    } => {
                        ui.heading(title.as_str());
                        ui.add_space(8.0);
                        ui.label(body.as_str());
                        close = self.modal_action(ui, "OK", || confirmed = true);
                    }
                    Modal::Message { title, body } => {
                        ui.heading(title.as_str());
                        ui.add_space(8.0);
                        Self::modal_scroll(ui, "modal_message", 300.0, |ui| {
                            ui.label(body.as_str());
                        });
                        ui.add_space(14.0);
                        if ui.button("OK").clicked() {
                            close = true;
                        }
                    }
                    Modal::AddToMod { selected, .. } => {
                        ui.heading(self.t("ui_add_to_mod_title"));
                        ui.label(self.t("ui_add_to_mod_prompt"));
                        ui.add_space(8.0);
                        self.modal_mod_combo(ui, "add_to_mod", selected);
                        let add_label = self.t("ui_add");
                        close = self.modal_action(ui, &add_label, || confirmed = true);
                    }
                    Modal::AddBundleToMod {
                        items,
                        selected,
                        ids,
                    } => {
                        ui.heading("Copy related items to mod");
                        for it in items.iter() {
                            ui.label(format!("{} · {}", it.entry.class, it.display_label()));
                        }
                        ui.add_space(8.0);
                        self.modal_mod_combo(ui, "add_bundle_to_mod", selected);
                        let mut assign_new = *ids == BundleIds::AssignNew;
                        if ui
                            .checkbox(&mut assign_new, "Assign new random ids (recommended)")
                            .changed()
                        {
                            *ids = if assign_new {
                                BundleIds::AssignNew
                            } else {
                                BundleIds::KeepOriginal
                            };
                        }
                        let add_label = self.t("ui_add");
                        close = self.modal_action(ui, &add_label, || confirmed = true);
                    }
                    Modal::RestoreMod { entries, selected } => {
                        ui.heading(self.t("ui_mod_restore"));
                        ui.label(self.t("ui_mod_restore_pick"));
                        ui.add_space(8.0);
                        let mut sel = *selected;
                        Self::modal_scroll(ui, "modal_restore", 240.0, |ui| {
                            for (i, entry) in entries.iter().enumerate() {
                                let name = entry
                                    .file_name()
                                    .map(|n| n.to_string_lossy())
                                    .unwrap_or_default();
                                ui.selectable_value(&mut sel, i, &*name);
                            }
                        });
                        *selected = sel;
                        close = self.modal_action(ui, "OK", || confirmed = true);
                    }
                    Modal::Whitelist { entries } => {
                        ui.heading(self.t("ui_conflicts_whitelist"));
                        ui.label(self.t("ui_conflicts_whitelist_help"));
                        ui.add_space(8.0);
                        Self::modal_scroll(ui, "modal_whitelist", 280.0, |ui| {
                            for (label, selected) in entries.iter_mut() {
                                ui.checkbox(selected, label.as_str());
                            }
                        });
                        close = self.modal_action(ui, "OK", || confirmed = true);
                    }
                    Modal::UpdateAvailable(release) => {
                        ui.heading(self.t("ui_update_title"));
                        ui.add_space(8.0);
                        ui.label(self.tf(
                            "ui_update_available",
                            &[&release.tag, modforge_core::update::app_version()],
                        ));
                        close = self.modal_action(ui, "OK", || confirmed = true);
                    }
                    Modal::ExportCheck {
                        mod_index: _,
                        body,
                        errors,
                        warnings,
                    } => {
                        let key = if *errors > 0 {
                            "ui_export_check_errors"
                        } else {
                            "ui_export_check_warnings"
                        };
                        let title = self.tf(key, &[&errors.to_string(), &warnings.to_string()]);
                        ui.heading(title.as_str());
                        ui.add_space(8.0);
                        Self::modal_scroll(ui, "modal_about", 300.0, |ui| {
                            ui.label(body.as_str());
                        });
                        close = self.modal_action(ui, "OK", || confirmed = true);
                    }
                }
            });

        if !close {
            self.modal = Some(modal);
            return;
        }
        if !confirmed {
            self.pending_discard = None;
            return;
        }
        match modal {
            Modal::Confirm { action, .. } => self.run_confirm(action),
            Modal::AddToMod { item, selected } => self.add_item_to_mod(&item, selected),
            Modal::AddBundleToMod {
                items,
                selected,
                ids,
            } => self.add_bundle_to_mod(&items, selected, ids),
            Modal::RestoreMod { entries, selected } => {
                if let Some(entry) = entries.get(selected) {
                    self.restore_mod(entry);
                }
            }
            Modal::Whitelist { entries } => {
                self.conflict_prefs.whitelist = entries
                    .into_iter()
                    .filter(|(_, s)| *s)
                    .map(|(l, _)| l)
                    .collect();
                if let Some(forge) = &self.forge {
                    let _ = self
                        .conflict_prefs
                        .save(&forge.config_dir.join("conflict-checker.properties"));
                }
                if let Some(scan) = self.conflict_scan.take() {
                    self.refresh_conflict_report(&scan);
                    self.conflict_scan = Some(scan);
                }
            }
            Modal::UpdateAvailable(release) => open_in_browser(&release.url),
            Modal::ExportCheck { mod_index, .. } => {
                self.start_export(mod_index, GameRunningGate::Ask);
            }
            Modal::Message { .. } => {}
        }
    }

    /// Delete every entry inside `config_dir/<name>` (Trash or
    /// Backups), keeping the directory itself. Only ever called
    /// with those two fixed names from the confirm modal.
    fn clear_config_subdir(&mut self, name: &'static str, done_key: &'static str) {
        // Trash/Backups can hold whole mod trees: recursive
        // delete on a worker, result via ClearConfigSubdirDone.
        let dir = self.forge().config_dir.join(name);
        self.spawn_job("ui_loading", move |tx| {
            let mut failed = 0usize;
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    if modforge_core::pak::delete_recursively(&entry.path()).is_err() {
                        failed += 1;
                    }
                }
            }
            let _ = tx.send(JobMsg::ClearConfigSubdirDone {
                name,
                done_key,
                failed,
            });
        });
    }

    fn run_confirm(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::DeleteMod(index) => self.delete_mod(index),
            ConfirmAction::DeleteItem { mod_index, item } => {
                if let Some(m) = self.forge.as_mut().and_then(|f| f.mods.get_mut(mod_index)) {
                    m.items.retain(|i| i != &*item);
                }
                self.selected_item = None;
                self.success_key("ui_item_deleted", &[&item.id]);
            }
            ConfirmAction::DeleteStormRule(index) => {
                if let Some(editor) = &mut self.storm_editor
                    && index < editor.storm().rules.len()
                {
                    editor.storm_mut().rules.remove(index);
                    editor.dirty = true;
                    editor.selected = None;
                }
            }
            ConfirmAction::DiscardAndGo(page) => {
                self.item_editor = None;
                self.lang_editor = None;
                self.storm_editor = None;
                self.navigate(page);
            }
            ConfirmAction::EmptyTrash => self.clear_config_subdir("Trash", "ui_trash_emptied"),
            ConfirmAction::ClearBackups => {
                self.clear_config_subdir("Backups", "ui_backups_cleared");
            }
            ConfirmAction::DiscardPending => {
                // Clear the dirty flags the pending action would
                // overwrite, then run it through the normal entry
                // points (their guards now see clean state).
                if let Some(editor) = &mut self.item_editor {
                    editor.dirty = false;
                }
                if let Some(editor) = &mut self.lang_editor {
                    editor.dirty = false;
                }
                if let Some(editor) = &mut self.storm_editor {
                    editor.dirty = false;
                }
                self.scripts.dirty = false;
                // Reset forms to their saved state so the pending
                // open's own dirty guard does not prompt again.
                if let Some(m) = self.edit_mod.and_then(|i| self.forge.as_ref()?.mods.get(i)) {
                    self.mod_form = crate::pages::ModForm::from_mod(m);
                }
                if let Some(forge) = &self.forge {
                    self.settings = crate::pages::SettingsForm::from_config(&forge.user_config);
                }
                match self.pending_discard.take() {
                    Some(PendingDiscard::OpenItemEditor(item, source)) => {
                        self.open_item_editor(item, source);
                    }
                    Some(PendingDiscard::OpenLangEditorItem(item)) => {
                        self.open_lang_editor_item(&item);
                    }
                    Some(PendingDiscard::OpenLangEditorStandalone(key, value)) => {
                        self.open_lang_editor_standalone(key, value);
                    }
                    Some(PendingDiscard::OpenScript(index)) => self.scripts_open(index),
                    Some(PendingDiscard::ReloadScripts) => self.scripts_reload(),
                    Some(PendingDiscard::SwitchScriptsSource(selector)) => {
                        self.scripts.source = crate::pages::ScriptsSource::from_mod_index(selector);
                        self.scripts_reload();
                    }
                    Some(PendingDiscard::OpenModEdit(index)) => self.open_mod_edit(index),
                    Some(PendingDiscard::OpenSettings) => self.open_settings(),
                    Some(PendingDiscard::NewMod) => self.new_mod(),
                    None => {}
                }
            }
            ConfirmAction::ExportAnyway(index) => {
                self.start_export(index, GameRunningGate::Confirmed);
            }
            ConfirmAction::InstallAnyway(files) => {
                self.install_archives(files, GameRunningGate::Confirmed);
            }
            ConfirmAction::QuitAnyway => {
                // ctx not available here; the Closing state is acted on
                // next frame in ui().
                self.close_state = CloseState::Closing;
            }
        }
    }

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
            let mut taken: std::collections::HashSet<&str> = forge
                .game
                .items
                .iter()
                .chain(forge.mods.iter().flat_map(|m| m.items.iter()))
                .map(|i| i.id.as_str())
                .collect();
            taken.extend(items.iter().map(|i| i.id.as_str()));
            cloned = modforge_core::relations::clone_bundle(items, &taken);
            &cloned
        } else {
            items
        };
        let count = to_add.len();
        if let Some(m) = self.forge.as_mut().and_then(|f| f.mods.get_mut(mod_index)) {
            // deep_copy only needs the target id; don't clone the whole mod
            let stub = modforge_core::model::ModData::new(&target_id, "", "", "", "", "");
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

pub fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = TITLEBAR;
    visuals.faint_bg_color = SURFACE;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke.color = TITLEBAR;
    visuals.widgets.noninteractive.bg_fill = SURFACE;
    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(0x31, 0x32, 0x44);
    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(0x45, 0x47, 0x5a);
    visuals.widgets.active.bg_fill = ACCENT;
    ctx.set_visuals(visuals);
    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    ctx.set_global_style(style);
}

/// Add a system CJK font as fallback so Chinese/Japanese/Korean UI text and
/// mod data render on every OS (egui's bundled fonts have no CJK).
/// System fonts that cover CJK beyond the embedded subset (which only
/// has the UI translations' characters — game localization text needs
/// thousands more hanzi/hangul/kana). Discovery, in order:
/// fontconfig charset queries (Linux), known install paths per OS,
/// then a scan of the usual font directories. Returns font file bytes.
fn system_cjk_fonts() -> Vec<Vec<u8>> {
    let mut paths: Vec<PathBuf> = Vec::new();
    // fontconfig: ask for a font covering a hanzi, a traditional-only
    // hanzi, hangul and kana; distinct answers cover each script.
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    for charset in ["6ce2", "97d3", "ac00", "3042"] {
        if let Ok(out) = std::process::Command::new("fc-match")
            .args(["-f", "%{file}", &format!(":charset={charset}")])
            .output()
        {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !path.is_empty() {
                paths.push(path.into());
            }
        }
    }
    let candidates: &[&str] = &[
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\msjh.ttc",
        "C:\\Windows\\Fonts\\malgun.ttf",
        "C:\\Windows\\Fonts\\YuGothM.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/AppleSDGothicNeo.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        // Debian/Ubuntu, Fedora (google-noto-cjk), Arch, openSUSE, …
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-VF.ttf",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/usr/share/fonts/wqy-zenhei/wqy-zenhei.ttc",
        "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    ];
    paths.extend(candidates.iter().map(PathBuf::from));
    // Last resort: scan font dirs for anything CJK-flavoured.
    fn scan(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if depth == 0 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                scan(&path, depth - 1, out);
            } else {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if [
                    "cjk",
                    "notosanssc",
                    "notosanstc",
                    "notosansjp",
                    "notosanskr",
                    "wqy",
                    "nanum",
                    "droidsansfallback",
                ]
                .iter()
                .any(|k| name.contains(k))
                    && !name.contains("bold")
                    && !name.contains("serif")
                {
                    out.push(path);
                }
            }
        }
    }
    let mut scanned = Vec::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    for dir in [
        Some(PathBuf::from("/usr/share/fonts")),
        home.as_ref().map(|h| h.join(".local/share/fonts")),
        home.as_ref().map(|h| h.join(".fonts")),
    ]
    .into_iter()
    .flatten()
    {
        scan(&dir, 3, &mut scanned);
    }
    scanned.sort();
    paths.extend(scanned);

    let mut seen = std::collections::HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.clone()))
        .filter_map(|path| std::fs::read(path).ok())
        // sanity: a real font file, not an error page or empty stub
        .filter(|bytes| bytes.len() > 100_000)
        .take(4)
        .collect()
}

pub fn install_fonts(ctx: &egui::Context, system: Vec<Vec<u8>>) {
    // Embedded fallback subsets (assets/fonts/, scripts/subset-fonts.py):
    // egui's bundled font has no CJK/Cyrillic-ext/arrows, which rendered
    // as boxes on systems without a CJK font installed.
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [
        (
            "symbols",
            &include_bytes!("../../../assets/fonts/ModForgeSymbols.ttf")[..],
        ),
        (
            "cjk-subset",
            &include_bytes!("../../../assets/fonts/ModForgeCJK.otf")[..],
        ),
    ] {
        fonts.font_data.insert(
            name.to_owned(),
            std::sync::Arc::new(egui::FontData::from_static(bytes)),
        );
    }
    // System CJK fonts cover game/user text beyond the subset; they go
    // before the subset in the fallback list so full coverage wins.
    // Loaded off-thread at startup (see App::new); empty on the
    // first call.
    let system_count = system.len();
    for (i, bytes) in system.into_iter().enumerate() {
        fonts.font_data.insert(
            format!("cjk-system-{i}"),
            std::sync::Arc::new(egui::FontData::from_owned(bytes)),
        );
    }
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let list = fonts.families.entry(family).or_default();
        list.push("symbols".to_owned());
        list.extend((0..system_count).map(|i| format!("cjk-system-{i}")));
        list.push("cjk-subset".to_owned());
    }
    ctx.set_fonts(fonts);
}

fn spawn(program: &str, args: &[&str]) {
    let _ = std::process::Command::new(program).args(args).spawn();
}

pub fn open_in_file_manager(path: &Path) {
    #[cfg(target_os = "windows")]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let program = "xdg-open";
    spawn(program, &[&path.to_string_lossy()]);
}

pub fn open_in_browser(url: &str) {
    #[cfg(target_os = "windows")]
    spawn("rundll32", &["url.dll,FileProtocolHandler", url]);
    #[cfg(target_os = "macos")]
    spawn("open", &[url]);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    spawn("xdg-open", &[url]);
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
    fn successful_job_sends_only_its_own_message() {
        let (tx, rx) = channel();
        run_job_catching(&tx, "test job".to_owned(), true, JobRecovery::None, |tx| {
            let _ = tx.send(JobMsg::ArchiveDone(Ok("done".to_owned())));
        });
        assert!(matches!(
            rx.try_recv(),
            Ok(JobMsg::ArchiveDone(Ok(text))) if text == "done"
        ));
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
        app.forge = Some(Forge::new(dir));
        app
    }

    fn render(app: App) {
        // Install the app fonts (symbols subset) into the
        // harness context, or glyphs like ▶ panic as missing.
        let mut harness = Harness::builder()
            .with_size(egui::Vec2::new(1280.0, 800.0))
            // Crash-on-render smoke only: emoji in test data has
            // no glyph in the embedded subsets, and some ComboBoxes
            // still lack accessible names (tracked separately).
            .allow_missing_glyphs()
            .with_accessibility_check(false)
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
    fn splash_renders_without_forge() {
        let ctx = egui::Context::default();
        let (tx, rx) = channel();
        let dir = std::env::temp_dir().join(format!("modforge-smoke-{}", std::process::id()));
        let log = modforge_core::log::LogFile::in_config_dir(&dir);
        render(App::blank(&ctx, tx, rx, log));
    }

    #[test]
    fn every_page_renders_empty() {
        for page in Page::ALL {
            let mut app = test_app();
            app.page = page;
            render(app);
        }
    }

    fn populated_app() -> App {
        let mut app = test_app();
        let perk = modforge_core::data_tables::ItemEntry::by_class("Perk").unwrap();
        let mut m = modforge_core::model::ModData::new(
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
        app
    }

    #[test]
    fn pages_render_populated() {
        for page in [
            Page::Home,
            Page::Mods,
            Page::Items,
            Page::Lang,
            Page::Loadouts,
        ] {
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
