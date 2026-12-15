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
    pub const fn title_key(self) -> &'static str {
        match self {
            Page::Home => "ui_home",
            Page::Mods => "ui_mods",
            Page::ModEdit => "ui_mod_edit",
            Page::Items => "ui_items",
            Page::ItemEdit => "ui_item_edit",
            Page::Storm => "ui_storm",
            Page::Lang => "ui_localization",
            Page::LangEdit => "ui_localization_edit",
            Page::Archive => "ui_archive_title",
            Page::KcdConverter => "ui_kcd_title",
            Page::Loadouts => "ui_loadouts",
            Page::Conflicts => "ui_conflicts",
            Page::Audio => "ui_audio",
            Page::Skin => "ui_skin",
            Page::Merge => "ui_merge",
            Page::Scripts => "ui_scripts",
            Page::Config => "ui_config",
            Page::Settings => "ui_settings",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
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
        item: Box<ModItem>,
        selected: usize,
    },
    AddBundleToMod {
        items: Vec<ModItem>,
        selected: usize,
        new_ids: bool,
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
        item: Box<ModItem>,
    },
    DeleteStormRule(usize),
    DiscardAndGo(Page),
    QuitAnyway,
}

pub enum JobMsg {
    ForgeReady(Box<Forge>),
    UpdateAvailable(Release),
    Installed(Vec<String>, Vec<String>), // placed, errors
    Exported(String, Option<String>, Option<String>),
    ConflictScan(Box<ScanResult>),
    ArchiveDone(String, bool),
    KcdDone(Vec<String>, bool),
    Reloaded(Box<Forge>),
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
            && match (self.entry, other.entry) {
                (Some(a), Some(b)) => std::ptr::eq(a, b),
                (None, None) => true,
                _ => false,
            }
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
pub type LangRows = std::rc::Rc<Vec<LangRow>>;
/// Cache key for localization rows: (generation, source, language,
/// type filter, search).
pub type LangCacheKey = (u64, Option<usize>, Language, String, String);

/// One entry in the item navigation history: which mod (None = base
/// game), which class, which id. Stored by mod id, not index, so it
/// survives rescans and restarts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemHistoryEntry {
    pub mod_id: Option<String>,
    pub class: String,
    pub id: String,
}

pub struct App {
    pub forge: Option<Forge>,
    pub page: Page,
    pub source_page: Page,
    pub toasts: Vec<Toast>,
    pub modal: Option<Modal>,
    pub tx: Sender<JobMsg>,
    pub rx: Receiver<JobMsg>,
    pub busy: Option<String>,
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
    pub selected_item: Option<std::rc::Rc<ModItem>>,
    pub item_history: Vec<ItemHistoryEntry>,
    pub item_history_pos: Option<usize>,
    /// Icon textures by (source, icon id); `None` is a cached miss, so
    /// items without art do not rescan every icon on every frame.
    pub icon_cache: std::collections::HashMap<(Option<usize>, String), Option<egui::TextureHandle>>,
    /// Bumped whenever item data may have changed; cache keys include it
    /// so stale filter/bundle results are unrepresentable.
    pub items_generation: u64,
    pub filter_cache: Option<(FilterKey, std::rc::Rc<Vec<usize>>)>,
    pub bundle_cache: Option<(BundleKey, std::rc::Rc<Vec<ModItem>>)>,
    pub direct_bundle_cache: Option<(BundleKey, std::rc::Rc<Vec<ModItem>>)>,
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
    pub lang_type_filter: String,
    pub lang_search: String,
    pub lang_selected: Option<LangRow>,
    /// Cached localization rows; rebuilding them scans every item and
    /// clones every string, which at base-game scale ran per frame and
    /// made the page crawl. Key: (generation, source, language, type
    /// filter, search).
    pub lang_cache: Option<(LangCacheKey, LangRows)>,
    // settings form
    pub settings: crate::pages::SettingsForm,
    pub audio: crate::pages::AudioState,
    pub skin: crate::pages::SkinState,
    pub merge: crate::pages::MergeState,
    pub scripts: crate::pages::ScriptsState,
    pub config_doc: Option<modforge_core::cfg::CfgDocument>,
    pub config_path: Option<PathBuf>,
    pub config_dirty: bool,
    pub config_search: String,
    pub config_catalog_search: String,
    pub config_catalog_category: String,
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
    // archive / convert / kcd
    pub archive: crate::pages::ArchiveState,
    pub kcd: KcdPrefs,
    pub kcd_log: Vec<String>,
    // loadouts / conflicts
    pub loadouts: Loadouts,
    pub loadout_slot: modforge_core::mods::LoadoutSlot,
    pub loadout_available_sel: Option<String>,
    pub loadout_active_sel: Option<String>,
    pub conflict_prefs: ConflictPrefs,
    pub conflict_scan: Option<ScanResult>,
    pub conflict_report: Option<ConflictReport>,
    pub conflict_text: String,
}

impl App {
    pub fn new(ctx: &egui::Context) -> App {
        apply_theme(ctx);
        install_fonts(ctx);
        let (tx, rx) = channel();
        // boot services off the UI thread, splash meanwhile
        let tx2 = tx.clone();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let mut forge = Forge::new(modforge_core::paths::config_dir());
            forge.init();
            let _ = tx2.send(JobMsg::ForgeReady(Box::new(forge)));
            ctx2.request_repaint();
        });
        App {
            forge: None,
            page: Page::Home,
            source_page: Page::Home,
            toasts: Vec::new(),
            modal: None,
            tx,
            rx,
            busy: None,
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
            lang_type_filter: "All Attributes".to_owned(),
            lang_search: String::new(),
            lang_selected: None,
            lang_cache: None,
            settings: Default::default(),
            audio: crate::pages::AudioState::default(),
            skin: crate::pages::SkinState::default(),
            merge: crate::pages::MergeState::default(),
            scripts: crate::pages::ScriptsState::default(),
            config_doc: None,
            config_path: None,
            config_dirty: false,
            config_search: String::new(),
            config_catalog_search: String::new(),
            config_catalog_category: "All".to_owned(),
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
            archive: Default::default(),
            kcd: KcdPrefs::default(),
            kcd_log: Vec::new(),
            loadouts: Loadouts::new(),
            loadout_slot: modforge_core::mods::LoadoutSlot::Save1,
            loadout_available_sel: None,
            loadout_active_sel: None,
            conflict_prefs: ConflictPrefs::default(),
            conflict_scan: None,
            conflict_report: None,
            conflict_text: String::new(),
        }
    }

    pub fn t(&self, key: &str) -> String {
        match &self.forge {
            Some(f) => f.text(key, &[]),
            None => key.to_owned(),
        }
    }
    pub fn tf(&self, key: &str, args: &[&str]) -> String {
        match &self.forge {
            Some(f) => f.text(key, args),
            None => key.to_owned(),
        }
    }

    pub fn toast(&mut self, kind: ToastKind, text: String) {
        self.toasts.push(Toast {
            text,
            kind,
            born: Instant::now(),
        });
    }
    pub fn info(&mut self, text: String) {
        self.toast(ToastKind::Info, text);
    }
    pub fn success(&mut self, text: String) {
        self.toast(ToastKind::Success, text);
    }
    pub fn warn(&mut self, text: String) {
        self.toast(ToastKind::Warning, text);
    }
    pub fn error(&mut self, text: String) {
        self.toast(ToastKind::Error, text);
    }
    /// Keyed toasts: translate then toast in one call (the two-step
    /// form exists only where arguments borrow `self`).
    pub fn info_key(&mut self, key: &str, args: &[&str]) {
        let msg = self.tf(key, args);
        self.info(msg);
    }
    pub fn success_key(&mut self, key: &str, args: &[&str]) {
        let msg = self.tf(key, args);
        self.success(msg);
    }
    pub fn warn_key(&mut self, key: &str, args: &[&str]) {
        let msg = self.tf(key, args);
        self.warn(msg);
    }
    pub fn error_key(&mut self, key: &str, args: &[&str]) {
        let msg = self.tf(key, args);
        self.error(msg);
    }

    /// Set the busy label and run `job` on a thread with a sender
    /// for its result message.
    pub fn spawn_job(&mut self, busy_key: &str, job: impl FnOnce(Sender<JobMsg>) + Send + 'static) {
        self.busy = Some(self.t(busy_key));
        let tx = self.tx.clone();
        std::thread::spawn(move || job(tx));
    }

    /// Configured game dir, or warn (loadout wording) and None.
    pub fn game_dir_or_warn(&mut self) -> Option<String> {
        let game_dir = self.forge.as_ref().unwrap().user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            self.warn_key("ui_loadout_no_gamedir", &[]);
            None
        } else {
            Some(game_dir)
        }
    }

    /// Create parent dirs, write `contents`, toast success/error.
    pub fn write_file_toast(
        &mut self,
        dest: &Path,
        contents: impl AsRef<[u8]>,
        success_msg: String,
    ) -> bool {
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(dest, contents) {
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
        let dirty = self.item_editor.as_ref().is_some_and(|e| e.dirty)
            || self.lang_editor.as_ref().is_some_and(|e| e.dirty)
            || self.storm_editor.as_ref().is_some_and(|e| e.dirty);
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

    pub fn has_unsaved(&self) -> bool {
        !self.unexported.is_empty()
            || self.item_editor.as_ref().is_some_and(|e| e.dirty)
            || self.lang_editor.as_ref().is_some_and(|e| e.dirty)
            || self.storm_editor.as_ref().is_some_and(|e| e.dirty)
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
            match action {
                ConfirmAction::DeleteMod(i) => match remap(Some(*i)) {
                    Some(n) => *i = n,
                    None => self.modal = None,
                },
                ConfirmAction::DeleteItem { mod_index, .. } => match remap(Some(*mod_index)) {
                    Some(n) => *mod_index = n,
                    None => self.modal = None,
                },
                _ => {}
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
        let mut lines = text.lines();
        let pos = lines
            .next()
            .and_then(|l| l.strip_prefix("pos\t"))
            .and_then(|n| n.parse::<usize>().ok());
        self.item_history = lines
            .filter_map(|line| {
                let mut parts = line.splitn(3, '\t');
                let mod_id = parts.next()?;
                let class = parts.next()?;
                let id = parts.next()?;
                if class.is_empty() || id.is_empty() {
                    return None;
                }
                Some(ItemHistoryEntry {
                    mod_id: (!mod_id.is_empty()).then(|| mod_id.to_owned()),
                    class: class.to_owned(),
                    id: id.to_owned(),
                })
            })
            .collect();
        self.item_history_pos = pos.filter(|&p| p < self.item_history.len());
    }

    fn save_item_history(&self) {
        let Some(path) = self.item_history_path() else {
            return;
        };
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        let mut out = format!("pos\t{}\n", self.item_history_pos.unwrap_or(0));
        for e in &self.item_history {
            let _ = writeln!(
                out,
                "{}\t{}\t{}",
                clean(e.mod_id.as_deref().unwrap_or("")),
                clean(&e.class),
                clean(&e.id)
            );
        }
        let _ = modforge_core::util::write_atomic(&path, out.as_bytes());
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
        self.selected_item = Some(std::rc::Rc::new(item));
        if self.item_history.last() != Some(&entry) {
            self.item_history.push(entry);
            // "never clear" — but bound the file at a generous 10k
            // entries so it cannot grow without limit over years.
            if self.item_history.len() > 10_000 {
                let excess = self.item_history.len() - 10_000;
                self.item_history.drain(..excess);
            }
        }
        self.item_history_pos = Some(self.item_history.len() - 1);
        self.save_item_history();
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
        while pos >= 0 && (pos as usize) < self.item_history.len() {
            let entry = self.item_history[pos as usize].clone();
            match self.resolve_history_entry(&entry) {
                Ok(Some((source, item))) => {
                    self.item_source = source;
                    self.selected_item = Some(std::rc::Rc::new(item));
                    self.item_history_pos = Some(pos as usize);
                    self.save_item_history();
                    return;
                }
                Err(()) => return, // data not loaded yet; keep everything
                Ok(None) => {
                    // mod deleted or item gone: the only way an entry
                    // ever leaves the log
                    self.item_history.remove(pos as usize);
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
        self.save_item_history();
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
        self.kcd = KcdPrefs::load(&forge.config_dir.join("kcd-converter.properties"));
        self.loadouts = Loadouts::load(&forge.config_dir.join("loadouts.properties"));
        self.conflict_prefs =
            ConflictPrefs::load(&forge.config_dir.join("conflict-checker.properties"));
        self.conflict_text = forge.text("ui_conflicts_hint", &[]);
        self.recent =
            modforge_core::mods::RecentMods::load(&forge.config_dir.join("recent-mods.properties"));
        self.forge = Some(forge);
        self.load_item_history();
        // update check in background
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let state = self
            .forge
            .as_ref()
            .unwrap()
            .config_dir
            .join("update-check.properties");
        std::thread::spawn(move || {
            if let Some(release) = modforge_core::update::check(
                &state,
                modforge_core::update::app_version(),
                &modforge_core::update::fetch_latest,
            ) {
                let _ = tx.send(JobMsg::UpdateAvailable(release));
                ctx.request_repaint();
            }
        });
    }

    fn poll_jobs(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                JobMsg::ForgeReady(forge) => self.on_forge_ready(*forge, ctx),
                JobMsg::Reloaded(forge) => {
                    let msg = forge.text("ui_refresh_success", &[]);
                    let old = self.mod_ids();
                    self.on_forge_ready(*forge, ctx);
                    self.remap_after_rescan(&old);
                    self.success(msg);
                    self.busy = None;
                }
                JobMsg::UpdateAvailable(release) => {
                    // don't clobber a pending confirmation
                    if self.modal.is_none() {
                        self.modal = Some(Modal::UpdateAvailable(release));
                    }
                }
                JobMsg::Installed(placed, errors) => {
                    self.busy = None;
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
                JobMsg::Exported(name, bumped, error) => {
                    self.busy = None;
                    if let Some(error) = error {
                        self.error(error);
                    } else {
                        self.unexported.remove(&name);
                        self.success_key("ui_mod_exported", &[&name]);
                    }
                    if let Some(version) = bumped {
                        if let Some(forge) = &mut self.forge {
                            if let Some(m) = forge.mods.iter_mut().find(|m| m.id == name) {
                                m.mod_version = version.clone();
                            }
                        }
                        if self.edit_mod.is_some() {
                            self.mod_form.version = version.clone();
                        }
                        self.info_key("ui_version_bumped", &[&version]);
                    }
                }
                JobMsg::ConflictScan(scan) => {
                    self.busy = None;
                    let report = ConflictReport::from_scan(&scan, &self.conflict_prefs.whitelist);
                    self.conflict_text = modforge_core::conflicts::report_now(&report);
                    if !scan.warnings.is_empty() {
                        let _ = write!(
                            self.conflict_text,
                            "\n{}\n{}",
                            self.t("ui_conflicts_warnings"),
                            scan.warnings.join("\n")
                        );
                    }
                    self.conflict_report = Some(report);
                    self.conflict_scan = Some(*scan);
                }
                JobMsg::ArchiveDone(text, ok) => {
                    self.busy = None;
                    let title = if ok {
                        self.t("ui_archive_done_title")
                    } else {
                        self.t("ui_archive_error_title")
                    };
                    self.modal = Some(Modal::Message { title, body: text });
                }
                JobMsg::KcdDone(lines, ok) => {
                    self.busy = None;
                    self.kcd_log = lines;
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
        let ctx = ui.ctx().clone();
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
                Page::Mods => Some("mod_search"),
                Page::Items => Some("item_search"),
                Page::Lang => Some("lang_search"),
                Page::Config => Some("config_search"),
                _ => None,
            };
            if let Some(id) = id {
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
        if self.busy.is_some() || !self.toasts.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(forge) = &self.forge {
            let _ = forge.save_user_config();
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
                ui.label(egui::RichText::new("Loading game data …").color(MUTED));
                ui.add_space(16.0);
                ui.spinner();
            });
        });
}

impl App {
    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.label(
            egui::RichText::new("ModForge")
                .size(20.0)
                .strong()
                .color(ACCENT),
        );
        ui.add_space(12.0);
        let entries = [
            Page::Home,
            Page::Mods,
            Page::Loadouts,
            Page::Conflicts,
            Page::Items,
            Page::Lang,
            Page::Archive,
            Page::KcdConverter,
            Page::Audio,
            Page::Skin,
            Page::Merge,
            Page::Scripts,
            Page::Config,
        ];
        for page in entries {
            let label = self.t(page.title_key());
            let selected = self.page == page;
            let button = egui::Button::new(egui::RichText::new(label).size(15.0))
                .fill(if selected { TITLEBAR } else { SURFACE })
                .stroke(egui::Stroke::NONE)
                .min_size(egui::vec2(ui.available_width(), 40.0));
            if ui.add(button).clicked() {
                self.navigate(page);
            }
        }
        if let Some(busy) = &self.busy {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(egui::RichText::new(busy.clone()).color(MUTED).size(12.0));
            });
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            let label = self.t("ui_settings");
            let selected = self.page == Page::Settings;
            let button = egui::Button::new(egui::RichText::new(label).size(15.0))
                .fill(if selected { TITLEBAR } else { SURFACE })
                .stroke(egui::Stroke::NONE)
                .min_size(egui::vec2(ui.available_width(), 40.0));
            if ui.add(button).clicked() {
                self.settings = crate::pages::SettingsForm::from_config(
                    &self.forge.as_ref().unwrap().user_config,
                );
                self.navigate(Page::Settings);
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
            let color = match toast.kind {
                ToastKind::Info => TEXT,
                ToastKind::Success => SUCCESS,
                ToastKind::Warning => WARNING,
                ToastKind::Error => DANGER,
            };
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
        let mut clicked = None;
        ui.horizontal(|ui| {
            if ui.button(ok_label).clicked() {
                clicked = Some(true);
            }
            if ui.button(self.t("ui_cancel")).clicked() {
                clicked = Some(false);
            }
        });
        clicked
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
        let names: Vec<String> = self
            .forge
            .as_ref()
            .map(|f| f.mods.iter().map(|m| m.name.clone()).collect())
            .unwrap_or_default();
        let mut sel = *selected;
        egui::ComboBox::from_id_salt(id_salt)
            .selected_text(names.get(sel).cloned().unwrap_or_default())
            .show_ui(ui, |ui| {
                for (i, name) in names.iter().enumerate() {
                    ui.selectable_value(&mut sel, i, name);
                }
            });
        *selected = sel;
    }

    fn modal_ui(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.modal.take() else {
            return;
        };
        let mut close = false;
        let mut action: Option<ConfirmAction> = None;
        let mut add_to_mod: Option<(ModItem, usize)> = None;
        let mut add_bundle: Option<(Vec<ModItem>, usize, bool)> = None;
        let mut restore: Option<PathBuf> = None;
        let mut whitelist: Option<Vec<String>> = None;
        let mut open_url: Option<String> = None;
        let mut export_anyway: Option<usize> = None;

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
                        action: a,
                    } => {
                        ui.heading(title.as_str());
                        ui.add_space(8.0);
                        ui.label(body.as_str());
                        ui.add_space(14.0);
                        match self.modal_buttons(ui, "OK") {
                            Some(true) => {
                                action = Some(a.clone());
                                close = true;
                            }
                            Some(false) => close = true,
                            None => {}
                        }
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
                    Modal::AddToMod { item, selected } => {
                        ui.heading(self.t("ui_add_to_mod_title"));
                        ui.label(self.t("ui_add_to_mod_prompt"));
                        ui.add_space(8.0);
                        self.modal_mod_combo(ui, "add_to_mod", selected);
                        let sel = *selected;
                        ui.add_space(14.0);
                        match self.modal_buttons(ui, &self.t("ui_add")) {
                            Some(true) => {
                                add_to_mod = Some(((**item).clone(), sel));
                                close = true;
                            }
                            Some(false) => close = true,
                            None => {}
                        }
                    }
                    Modal::AddBundleToMod {
                        items,
                        selected,
                        new_ids,
                    } => {
                        ui.heading("Copy related items to mod");
                        for it in items.iter() {
                            ui.label(format!("{} · {}", it.entry.class, it.display_label()));
                        }
                        ui.add_space(8.0);
                        self.modal_mod_combo(ui, "add_bundle_to_mod", selected);
                        let sel = *selected;
                        ui.checkbox(new_ids, "Assign new random ids (recommended)");
                        ui.add_space(14.0);
                        match self.modal_buttons(ui, &self.t("ui_add")) {
                            Some(true) => {
                                add_bundle = Some((items.clone(), sel, *new_ids));
                                close = true;
                            }
                            Some(false) => close = true,
                            None => {}
                        }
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
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                ui.selectable_value(&mut sel, i, name);
                            }
                        });
                        *selected = sel;
                        ui.add_space(14.0);
                        match self.modal_buttons(ui, "OK") {
                            Some(true) => {
                                restore = entries.get(sel).cloned();
                                close = true;
                            }
                            Some(false) => close = true,
                            None => {}
                        }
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
                        ui.add_space(14.0);
                        match self.modal_buttons(ui, "OK") {
                            Some(true) => {
                                whitelist = Some(
                                    entries
                                        .iter()
                                        .filter(|(_, s)| *s)
                                        .map(|(l, _)| l.clone())
                                        .collect(),
                                );
                                close = true;
                            }
                            Some(false) => close = true,
                            None => {}
                        }
                    }
                    Modal::UpdateAvailable(release) => {
                        ui.heading(self.t("ui_update_title"));
                        ui.add_space(8.0);
                        ui.label(self.tf(
                            "ui_update_available",
                            &[&release.tag, modforge_core::update::app_version()],
                        ));
                        ui.add_space(14.0);
                        match self.modal_buttons(ui, "OK") {
                            Some(true) => {
                                open_url = Some(release.url.clone());
                                close = true;
                            }
                            Some(false) => close = true,
                            None => {}
                        }
                    }
                    Modal::ExportCheck {
                        mod_index,
                        body,
                        errors,
                        warnings,
                    } => {
                        let title = if *errors > 0 {
                            self.tf(
                                "ui_export_check_errors",
                                &[&errors.to_string(), &warnings.to_string()],
                            )
                        } else {
                            self.tf(
                                "ui_export_check_warnings",
                                &[&errors.to_string(), &warnings.to_string()],
                            )
                        };
                        ui.heading(title.as_str());
                        ui.add_space(8.0);
                        Self::modal_scroll(ui, "modal_about", 300.0, |ui| {
                            ui.label(body.as_str());
                        });
                        ui.add_space(14.0);
                        match self.modal_buttons(ui, "OK") {
                            Some(true) => {
                                export_anyway = Some(*mod_index);
                                close = true;
                            }
                            Some(false) => close = true,
                            None => {}
                        }
                    }
                }
            });

        if !close {
            self.modal = Some(modal);
        }
        if let Some(action) = action {
            self.run_confirm(action);
        }
        if let Some((item, mod_index)) = add_to_mod {
            self.add_item_to_mod(&item, mod_index);
        }
        if let Some((items, mod_index, new_ids)) = add_bundle {
            self.add_bundle_to_mod(&items, mod_index, new_ids);
        }
        if let Some(entry) = restore {
            self.restore_mod(&entry);
        }
        if let Some(labels) = whitelist {
            self.conflict_prefs.whitelist = labels.into_iter().collect();
            if let Some(forge) = &self.forge {
                let _ = self
                    .conflict_prefs
                    .save(&forge.config_dir.join("conflict-checker.properties"));
            }
            if let Some(scan) = &self.conflict_scan {
                let report = ConflictReport::from_scan(scan, &self.conflict_prefs.whitelist);
                self.conflict_text = modforge_core::conflicts::report_now(&report);
                self.conflict_report = Some(report);
            }
        }
        if let Some(url) = open_url {
            open_in_browser(&url);
        }
        if let Some(mod_index) = export_anyway {
            self.start_export(mod_index);
        }
    }

    fn run_confirm(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::DeleteMod(index) => self.delete_mod(index),
            ConfirmAction::DeleteItem { mod_index, item } => {
                if let Some(forge) = &mut self.forge {
                    if let Some(m) = forge.mods.get_mut(mod_index) {
                        m.items.retain(|i| i != &*item);
                    }
                }
                self.selected_item = None;
                self.success_key("ui_item_deleted", &[&item.id]);
            }
            ConfirmAction::DeleteStormRule(index) => {
                if let Some(editor) = &mut self.storm_editor {
                    if index < editor.storm().rules.len() {
                        editor.storm_mut().rules.remove(index);
                        editor.dirty = true;
                        editor.selected = None;
                    }
                }
            }
            ConfirmAction::DiscardAndGo(page) => {
                self.item_editor = None;
                self.lang_editor = None;
                self.storm_editor = None;
                self.navigate(page);
            }
            ConfirmAction::QuitAnyway => {
                // ctx not available here; the Closing state is acted on
                // next frame in ui().
                self.close_state = CloseState::Closing;
            }
        }
    }

    pub fn add_bundle_to_mod(&mut self, items: &[ModItem], mod_index: usize, new_ids: bool) {
        let Some(forge) = &self.forge else { return };
        let Some(target) = forge.mods.get(mod_index) else {
            self.warn_key("ui_select_mod_first", &[]);
            return;
        };
        let target_id = target.id.clone();
        let target_name = target.name.clone();
        let to_add: Vec<ModItem> = if new_ids {
            let mut taken: std::collections::HashSet<String> = forge
                .game
                .items
                .iter()
                .chain(forge.mods.iter().flat_map(|m| m.items.iter()))
                .map(|i| i.id.clone())
                .collect();
            taken.extend(items.iter().map(|i| i.id.clone()));
            modforge_core::relations::clone_bundle(items, &taken)
        } else {
            items.to_vec()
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
                if (name.contains("cjk")
                    || name.contains("notosanssc")
                    || name.contains("notosanstc")
                    || name.contains("notosansjp")
                    || name.contains("notosanskr")
                    || name.contains("wqy")
                    || name.contains("nanum")
                    || name.contains("droidsansfallback"))
                    && !name.contains("bold")
                    && !name.contains("serif")
                {
                    out.push(path);
                }
            }
        }
    }
    let mut scanned = Vec::new();
    scan(Path::new("/usr/share/fonts"), 3, &mut scanned);
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        scan(&home.join(".local/share/fonts"), 3, &mut scanned);
        scan(&home.join(".fonts"), 3, &mut scanned);
    }
    scanned.sort();
    paths.extend(scanned);

    let mut seen = std::collections::HashSet::new();
    let mut fonts = Vec::new();
    for path in paths {
        if fonts.len() >= 4 {
            break;
        }
        if !seen.insert(path.clone()) {
            continue;
        }
        if let Ok(bytes) = std::fs::read(&path) {
            // sanity: a real font file, not an error page or empty stub
            if bytes.len() > 100_000 {
                fonts.push(bytes);
            }
        }
    }
    fonts
}

pub fn install_fonts(ctx: &egui::Context) {
    // Embedded fallback subsets (assets/fonts/, scripts/subset-fonts.py):
    // egui's bundled font has no CJK/Cyrillic-ext/arrows, which rendered
    // as boxes on systems without a CJK font installed.
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "symbols".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
            "../../../assets/fonts/ModForgeSymbols.ttf"
        ))),
    );
    fonts.font_data.insert(
        "cjk-subset".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
            "../../../assets/fonts/ModForgeCJK.otf"
        ))),
    );
    // System CJK fonts cover game/user text beyond the subset; they go
    // before the subset in the fallback list so full coverage wins.
    let system = system_cjk_fonts();
    for (i, bytes) in system.into_iter().enumerate() {
        fonts.font_data.insert(
            format!("cjk-system-{i}"),
            std::sync::Arc::new(egui::FontData::from_owned(bytes)),
        );
    }
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let list = fonts.families.entry(family).or_default();
        list.push("symbols".to_owned());
        let mut i = 0;
        while fonts.font_data.contains_key(&format!("cjk-system-{i}")) {
            list.push(format!("cjk-system-{i}"));
            i += 1;
        }
        list.push("cjk-subset".to_owned());
    }
    ctx.set_fonts(fonts);
}

pub fn open_in_file_manager(path: &Path) {
    #[cfg(target_os = "windows")]
    let cmd = ("explorer", vec![path.to_string_lossy().into_owned()]);
    #[cfg(target_os = "macos")]
    let cmd = ("open", vec![path.to_string_lossy().into_owned()]);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let cmd = ("xdg-open", vec![path.to_string_lossy().into_owned()]);
    let _ = std::process::Command::new(cmd.0).args(&cmd.1).spawn();
}

pub fn open_in_browser(url: &str) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}
