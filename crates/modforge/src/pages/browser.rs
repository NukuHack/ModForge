//! Unified Browser page: one sidebar entry over the Files,
//! Items, Storm, Localization, Textures, Audio, Materials,
//! ADB and Scripts kinds. One list per kind, one detail pane
//! per selected row: the kind's typed section plus a
//! collapsible raw file section (XML tree editor / text /
//! hex paging / clone / extract / save / save-as / copy
//! path; row kinds open the containing XML at the row,
//! highlighted). No view mode. Switching kinds only
//! changes which state is shown — loaded data and dirty
//! edits persist in their own state, and nothing loads by
//! itself (each body's Load button stays the deliberate
//! trigger). The KCD Texture Exporter/Importer page stays
//! separate; Textures here is browse/preview/clone/PNG.

use super::{
    kind_controls, list_key, load_prompt, muted_label, page_header_with_action, stepped_pos, App,
    BrowserKind, FilesTarget, ListKey,
};
use crate::app::{GotoIdentity, LoadPolicy, PendingSelection, SelectionId};

/// Whether a goto identity can land now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GotoOutcome {
    Selected,
    NotLoaded,
    NotFound,
}

fn basename(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned()
}

/// Pool data for a pointed source: the mod itself, or the
/// base game. A vanished mod index is `None`, never the base
/// game — a namesake row from another source must not be
/// selected (or reported loaded) in its place.
fn source_data<'a>(
    forge: &'a modforge_core::services::Forge,
    source: &super::PageSource,
) -> Option<&'a modforge_core::model::ModData> {
    match source.mod_index() {
        Some(i) => forge.mods.get(i),
        None => Some(&forge.game),
    }
}

/// History selection identity as a goto identity.
pub fn goto_identity_for_selection(selection: &SelectionId) -> GotoIdentity {
    match selection {
        SelectionId::File { inner, origin } => GotoIdentity::FileRow {
            inner: inner.clone(),
            origin: origin.clone(),
        },
        SelectionId::Item { class, id, path } => GotoIdentity::ItemRow {
            class: class.clone(),
            id: id.clone(),
            path: Some(path.clone()),
        },
        SelectionId::Lang { key } => GotoIdentity::LangKey(key.clone()),
        SelectionId::Script { inner } | SelectionId::Entity { inner } => {
            GotoIdentity::InnerExact(inner.clone())
        }
    }
}

impl App {
    /// Browser list keyboard for `kind`: Up/Down/Enter,
    /// guarded by modal + focus (see `list_key`). Audio
    /// Space keeps its stricter nothing-focused guard.
    pub(super) fn list_keyboard(&self, ui: &egui::Ui, kind: BrowserKind) -> Option<ListKey> {
        if self.modal.is_some() {
            return None;
        }
        list_key(ui, kind.search_id())
    }

    /// Record a list's rendered row range (keyboard scroll).
    pub(super) const fn note_list_visible(
        &mut self,
        id: &'static str,
        range: std::ops::Range<usize>,
    ) {
        self.browser.list_visible = Some((id, range));
    }

    /// Queue a scroll so row `pos` is visible, only when
    /// it is outside the last rendered range (minimal
    /// scroll: align to the edge it crossed).
    pub(super) fn scroll_list_to(&mut self, id: &'static str, pos: usize, row_h: f32, height: f32) {
        let visible = match &self.browser.list_visible {
            Some((seen, range)) if *seen == id => Some(range.clone()),
            _ => None,
        };
        let offset = match visible {
            Some(range) if range.contains(&pos) => return,
            Some(range) if pos < range.start => pos as f32 * row_h,
            Some(_) => ((pos + 1) as f32 * row_h - height).max(0.0),
            None => (pos as f32 * row_h - height / 2.0).max(0.0),
        };
        self.browser.list_scroll = Some((id, offset));
    }

    /// One Browser list keyboard step: Up/Down selects the
    /// stepped row of `indices` (scrolling it into view),
    /// Enter reports activation. Returns `(select, enter)`;
    /// a keyboard select is exactly `select.is_some()`. The
    /// eight hand-copied match blocks in the kind pages
    /// differed only in list id, row height and how the
    /// selected position is found.
    pub(super) fn list_key_step(
        &mut self,
        key: Option<ListKey>,
        indices: &[usize],
        selected: Option<usize>,
        id: &'static str,
        row_h: f32,
        height: f32,
    ) -> (Option<usize>, bool) {
        let pos = indices.iter().position(|&i| Some(i) == selected);
        self.list_key_step_pos(key, indices, pos, id, row_h, height)
    }

    /// [`Self::list_key_step`] with the selected position
    /// already found (Items/Localization select by identity,
    /// not by stored index).
    pub(super) fn list_key_step_pos(
        &mut self,
        key: Option<ListKey>,
        indices: &[usize],
        pos: Option<usize>,
        id: &'static str,
        row_h: f32,
        height: f32,
    ) -> (Option<usize>, bool) {
        match key {
            Some(ListKey::Up | ListKey::Down) => {
                match stepped_pos(pos, indices.len(), key == Some(ListKey::Down)) {
                    Some(pos) => {
                        self.scroll_list_to(id, pos, row_h, height);
                        (Some(indices[pos]), false)
                    }
                    None => (None, false),
                }
            }
            Some(ListKey::Enter) => (None, true),
            None => (None, false),
        }
    }

    /// Pending keyboard scroll offset for list `id`.
    pub(super) fn take_list_scroll(&mut self, id: &'static str) -> Option<f32> {
        match self.browser.list_scroll {
            Some((seen, offset)) if seen == id => {
                self.browser.list_scroll = None;
                Some(offset)
            }
            _ => None,
        }
    }

    /// Selector label for a source (status lines): base
    /// game, mod id, or the opened folder/pak path.
    pub(super) fn source_label_for(&self, source: &super::PageSource) -> String {
        match source {
            super::PageSource::BaseGame => self.t("ui_base_game"),
            super::PageSource::Mod(index) => self
                .forge
                .as_ref()
                .and_then(|forge| forge.mods.get(*index))
                .map_or_else(|| format!("mod {index}"), |m| format!("mod {}", m.id)),
            super::PageSource::Custom(path) => path.display().to_string(),
        }
    }

    /// Status text for a kind whose pointed source is not
    /// the loaded one: never-loaded vs loaded-elsewhere
    /// stay distinguishable, and Load is named as the
    /// switch (selecting alone loads nothing).
    pub(super) fn not_loaded_status(
        &self,
        pointed: &super::PageSource,
        loaded: Option<&super::PageSource>,
    ) -> String {
        match loaded {
            Some(loaded) if loaded != pointed => self.tf(
                "ui_loaded_selector_at",
                &[
                    self.source_label_for(loaded).as_str(),
                    self.source_label_for(pointed).as_str(),
                ],
            ),
            _ => self.tf(
                "ui_source_not_loaded",
                &[self.source_label_for(pointed).as_str()],
            ),
        }
    }

    /// The one empty-list wording shape: loaded-but-empty
    /// ("in this source") vs filtered-to-empty ("match
    /// the current search/filter") — never the same line
    /// for both, on any kind.
    pub(super) fn empty_list_label(&self, ui: &mut egui::Ui, total: usize, noun: &str) {
        let key = if total == 0 {
            "ui_no_entries_in_source"
        } else {
            "ui_no_entries_match"
        };
        muted_label(ui, self.tf(key, &[noun]));
    }

    /// The kind toolbar row: source selector + Open + search
    /// (see `kind_toolbar`), then the kind's own controls in
    /// the same row. Returns the opened folder/pak/file, if
    /// any, for the caller to load.
    pub(super) fn kind_toolbar_row(
        &mut self,
        ui: &mut egui::Ui,
        kind: BrowserKind,
        spec: &super::KindToolbar<'_>,
        mut extra: impl FnMut(&mut App, &mut egui::Ui),
    ) -> Option<std::path::PathBuf> {
        let mut open = None;
        kind_controls(ui, |ui| {
            let mods: &[modforge_core::model::ModData] =
                self.forge.as_ref().map_or(&[], |f| f.mods.as_slice());
            let labels = super::ModSelectorLabels {
                mod_label: self.t("ui_mod"),
                base_game: self.t("ui_base_game"),
                not_found: self.t("ui_mods_not_Found"),
            };
            let list = &mut self.browser.kinds[kind].list;
            open = super::kind_toolbar(
                ui,
                mods,
                &labels,
                &mut list.pointed,
                &mut list.pending_source,
                &mut list.search,
                spec,
            );
            extra(self, ui);
        });
        open
    }

    /// Status line for a list kind: loaded source label +
    /// count (+ unsaved marker), or the not-loaded wording.
    /// `source_label` empty = derive from the pointed source;
    /// `count` is the preformatted `kind_count` text.
    #[allow(
        clippy::too_many_arguments,
        reason = "one argument per status-line input; a struct would just rename them"
    )]
    pub(super) fn kind_status_text(
        &self,
        loaded: bool,
        pointed: &super::PageSource,
        source_label: &str,
        loaded_source: Option<&super::PageSource>,
        count: &str,
        dirty: bool,
    ) -> String {
        if loaded {
            let label = if source_label.is_empty() {
                self.source_label_for(pointed)
            } else {
                source_label.to_owned()
            };
            format!(
                "{label} — {count}{}",
                if dirty { " · unsaved changes" } else { "" }
            )
        } else {
            self.not_loaded_status(pointed, loaded_source)
        }
    }

    /// The list-column head every kind shares: Load prompt
    /// when not loaded, empty-list wording when loaded but
    /// filtered to nothing. Returns true on click; the
    /// caller enqueues `load` FIFO — while another load
    /// runs the prompt stays clickable and queues; queued
    /// shows Queued… (click cancels), running Loading….
    #[allow(
        clippy::too_many_arguments,
        reason = "one argument per prompt input; a struct would just rename them"
    )]
    pub(super) fn list_load_prompt(
        &self,
        ui: &mut egui::Ui,
        loaded: bool,
        load: &crate::app::QueuedLoad,
        load_label: &str,
        note: &str,
        filtered_empty: bool,
        total: usize,
        noun: &str,
    ) -> bool {
        if loaded {
            if filtered_empty {
                self.empty_list_label(ui, total, noun);
            }
            return false;
        }
        let label = self.queued_load_label(load, load_label);
        load_prompt(ui, &label, note)
    }

    /// Drop one kind's filtered-row cache (the next frame
    /// refilters). The one place that knows where each
    /// kind's cache lives.
    pub(super) fn invalidate_filter_cache(&mut self, kind: BrowserKind) {
        match kind {
            BrowserKind::Files => {
                self.files.filter_cache = None;
                self.files.type_cache = None;
            }
            BrowserKind::Textures => {
                self.textures.filter_cache = None;
                self.textures.type_cache = None;
                self.textures.texture_rows_cache = None;
                self.textures.texture_total_cache = None;
            }
            BrowserKind::Audio => self.audio.filter_cache = None,
            BrowserKind::Materials => self.materials.filter_cache = None,
            BrowserKind::Adb => self.adb.filter_cache = None,
            BrowserKind::Scripts => self.scripts.filtered_cache = None,
            BrowserKind::Items | BrowserKind::Storm => self.filter_cache = None,
            BrowserKind::Localization => self.lang_filtered = None,
        }
    }

    /// Load one kind from `source` (the deliberate Load
    /// action). Pool kinds with a mod source full-load
    /// that mod; with the base game they ride game data /
    /// language loading (false: callers handle those).
    pub(crate) fn load_kind(&mut self, kind: BrowserKind, source: &super::PageSource) -> bool {
        match kind {
            BrowserKind::Files => {
                self.load_files_source(FilesTarget::Shared, BrowserKind::Files, source);
            }
            BrowserKind::Textures => {
                self.load_files_source(FilesTarget::Textures, BrowserKind::Textures, source);
            }
            BrowserKind::Audio => self.load_audio_source(source),
            BrowserKind::Materials => self.load_materials_source(source),
            BrowserKind::Adb => self.load_adb_source(source),
            BrowserKind::Scripts => self.scripts_reload(),
            BrowserKind::Items | BrowserKind::Storm | BrowserKind::Localization => {
                match source.mod_index() {
                    Some(index) => {
                        self.ensure_mod_loaded_async(index, None);
                    }
                    None => return false,
                }
            }
        }
        true
    }

    /// The source a kind's selector currently points at.
    pub(crate) fn pointed_source(&self, kind: BrowserKind) -> super::PageSource {
        self.browser.kinds[kind].list.pointed.clone()
    }

    /// The one navigation funnel: every relation click,
    /// Files→editor jump, Show in Files and history restore
    /// lands through here. Presets the target kind's pointed
    /// source/search/type filter/tab, parks the identity as
    /// `pending_selection`, and selects it as soon as the
    /// kind is loaded for that source. `LoadPolicy::Never`
    /// (relations) loads nothing — the target's Load button
    /// is the deliberate next click and the pending selection
    /// lands with it. `OnClick` (Open in … editor, Show in
    /// Files) loads just that kind on the click. Loaded but
    /// absent is reported; a namesake from another source is
    /// never selected.
    pub(crate) fn goto(
        &mut self,
        kind: BrowserKind,
        identity: GotoIdentity,
        source: super::PageSource,
        policy: LoadPolicy,
    ) {
        self.set_browser(kind);
        self.page = crate::app::Page::Browser;
        // Pool kinds accept base/mod only; a custom-folder
        // source normalizes to its mod index (existing
        // editor-jump behavior), so pending source always
        // equals the pointed source it waits on.
        let source = match kind {
            BrowserKind::Items
            | BrowserKind::Storm
            | BrowserKind::Localization
            | BrowserKind::Scripts => super::PageSource::from_mod_index(source.mod_index()),
            _ => source,
        };
        // Selectors/search after the switch: set_browser
        // restores the kind's saved state, presets must win.
        {
            let list = &mut self.browser.kinds[kind].list;
            list.pointed = source.clone();
            match (&identity, kind) {
                (GotoIdentity::LangKey(key), _) => list.search.clone_from(key),
                (GotoIdentity::ContainingFile(_), BrowserKind::Localization) => {
                    list.search.clear();
                }
                _ => list.search = basename(identity.label()),
            }
            match kind {
                BrowserKind::Textures => "dds,dds.*,tif,tiff".clone_into(&mut list.type_filter),
                BrowserKind::Files => list.type_filter.clear(),
                _ => {}
            }
        }
        self.invalidate_filter_cache(kind);
        match kind {
            BrowserKind::Scripts => {
                let tab = if modforge_core::util::ends_with_ignore_case(identity.label(), ".ent") {
                    super::ScriptsTab::Entities
                } else {
                    super::ScriptsTab::Scripts
                };
                self.set_scripts_tab(tab);
                if let crate::app::KindExtra::Scripts { source_chosen, .. } =
                    &mut self.browser.kinds[BrowserKind::Scripts].extra
                {
                    *source_chosen = true;
                }
            }
            BrowserKind::Localization if matches!(identity, GotoIdentity::LangKey(_)) => {
                // A relation to a key starts from no selection;
                // the pending selection re-selects it when the
                // language is loaded (or lands after Load).
                self.set_lang_selected(None);
            }
            _ => {}
        }
        self.browser.pending_selection = Some(PendingSelection {
            kind,
            identity,
            source: source.clone(),
        });
        self.apply_pending_selection();
        if self.browser.pending_selection.is_some() && policy == LoadPolicy::OnClick {
            // Queue the load this click needs; clicking
            // through kinds never waits on a running load.
            let load = match (kind, source.mod_index()) {
                (BrowserKind::Localization, None) if !self.kind_load_state(kind).is_loaded() => {
                    // The chosen language may not be in the
                    // game-data snapshot; load it directly.
                    Some(crate::app::QueuedLoad::Language(self.lang_choice()))
                }
                (BrowserKind::Items | BrowserKind::Storm | BrowserKind::Localization, None) => {
                    Some(crate::app::QueuedLoad::GameData)
                }
                (
                    BrowserKind::Items | BrowserKind::Storm | BrowserKind::Localization,
                    Some(index),
                ) => self.mod_content_load(index),
                _ => Some(crate::app::QueuedLoad::kind(kind, source)),
            };
            if let Some(load) = load {
                self.enqueue_load(load);
            }
        }
        self.record_nav();
    }

    /// Clickable relation → goto target. Origin is the item
    /// source the relation was clicked from; relations never
    /// load (`LoadPolicy::Never`).
    pub(crate) fn goto_relation(&mut self, link: &super::AttrLink) {
        use super::AttrLink;
        let origin = super::PageSource::from_mod_index(self.item_source());
        let (kind, identity) = match link {
            AttrLink::Item(id) => (BrowserKind::Items, GotoIdentity::ItemId(id.clone())),
            AttrLink::Localization(key) => (
                BrowserKind::Localization,
                GotoIdentity::LangKey(key.clone()),
            ),
            AttrLink::Texture(icon) => {
                let name = basename(icon);
                let stem = name
                    .strip_suffix(".dds")
                    .or_else(|| name.strip_suffix(".DDS"))
                    .unwrap_or(&name)
                    .to_owned();
                (BrowserKind::Textures, GotoIdentity::InnerContains(stem))
            }
            AttrLink::File(path) => (
                BrowserKind::Files,
                GotoIdentity::InnerSuffix(path.replace('\\', "/")),
            ),
            AttrLink::Audio(name) => (
                BrowserKind::Audio,
                GotoIdentity::InnerContains(basename(name)),
            ),
            AttrLink::Script(name) => (
                BrowserKind::Scripts,
                GotoIdentity::InnerContains(basename(name)),
            ),
            AttrLink::Material(path) => (
                BrowserKind::Materials,
                GotoIdentity::InnerContains(basename(path)),
            ),
            AttrLink::Adb(name) => (
                BrowserKind::Adb,
                GotoIdentity::InnerContains(basename(name)),
            ),
            AttrLink::Unresolved => return,
        };
        self.goto(kind, identity, origin, LoadPolicy::Never);
    }

    /// Jump from a file row to its typed editor: same
    /// source, search preset to the file, selected when the
    /// kind is loaded — otherwise that kind loads now (the
    /// click is the deliberate trigger). Row kinds land on
    /// their list (containing file), no row invented.
    pub(crate) fn open_in_editor(&mut self, entry: &modforge_core::files::IndexedFile) {
        let Some(kind) = editor_kind_for(&entry.inner, &entry.source) else {
            return;
        };
        let source = self.current_source();
        let identity = match kind {
            BrowserKind::Items | BrowserKind::Storm | BrowserKind::Localization => {
                GotoIdentity::ContainingFile(entry.inner.clone())
            }
            _ => GotoIdentity::InnerExact(entry.inner.clone()),
        };
        self.goto(kind, identity, source, LoadPolicy::OnClick);
    }

    /// Show a file in the Files kind: exact inner path,
    /// same source, Files loads on the click if needed.
    pub(crate) fn show_in_files(&mut self, inner: &str, source: super::PageSource) {
        self.goto(
            BrowserKind::Files,
            GotoIdentity::InnerExact(inner.to_owned()),
            source,
            LoadPolicy::OnClick,
        );
    }

    /// Source the current kind is pointed at (selector value,
    /// loaded or not): the anchor for Load-all and jumps.
    pub(crate) fn current_source(&self) -> super::PageSource {
        self.browser.current().list.pointed.clone()
    }

    /// Apply the pending goto selection once its kind has
    /// the data; called every Browser frame, no-op otherwise.
    /// Loaded-but-absent reports and clears; pointing the
    /// selector elsewhere abandons it (deliberate), so a
    /// later load never surprises with a stale selection.
    pub(crate) fn apply_pending_selection(&mut self) {
        let Some(pending) = self.browser.pending_selection.clone() else {
            return;
        };
        if self.browser.kinds[pending.kind].list.pointed != pending.source {
            self.browser.pending_selection = None;
            return;
        }
        match self.goto_outcome(pending.kind, &pending.identity, &pending.source) {
            GotoOutcome::Selected => {
                self.browser.pending_selection = None;
                self.select_goto(pending.kind, &pending.identity, &pending.source);
            }
            GotoOutcome::NotFound => {
                self.browser.pending_selection = None;
                self.warn(format!(
                    "Not found in {}: {}",
                    self.t(pending.kind.title_key()),
                    pending.identity.label()
                ));
            }
            GotoOutcome::NotLoaded => {}
        }
    }

    /// Peek whether a goto identity can land now, without
    /// mutating selection (history restore drops gone rows,
    /// keeps unloaded ones).
    pub(crate) fn goto_outcome(
        &self,
        kind: BrowserKind,
        identity: &GotoIdentity,
        source: &super::PageSource,
    ) -> GotoOutcome {
        let loaded = self.kind_load_state(kind).is_loaded();
        match identity {
            GotoIdentity::ContainingFile(_) => {
                if loaded {
                    GotoOutcome::Selected
                } else {
                    GotoOutcome::NotLoaded
                }
            }
            GotoIdentity::ItemId(_) | GotoIdentity::ItemRow { .. } => {
                if self.find_goto_item(identity, source).is_some() {
                    GotoOutcome::Selected
                } else if source.mod_index().is_some()
                    && !self.forge.as_ref().is_some_and(|f| f.game_data_loaded)
                {
                    // Origin mod searched; base game may still
                    // hold it once game data loads.
                    GotoOutcome::NotLoaded
                } else if loaded {
                    GotoOutcome::NotFound
                } else {
                    GotoOutcome::NotLoaded
                }
            }
            GotoIdentity::LangKey(key) => {
                if !loaded {
                    GotoOutcome::NotLoaded
                } else if self
                    .forge
                    .as_ref()
                    .and_then(|forge| {
                        source_data(forge, source)?
                            .localizations
                            .get(&self.lang_choice())
                    })
                    .is_some_and(|map| map.contains_key(key))
                {
                    GotoOutcome::Selected
                } else {
                    GotoOutcome::NotFound
                }
            }
            _ => {
                if kind == BrowserKind::Scripts
                    && modforge_core::util::ends_with_ignore_case(identity.label(), ".ent")
                    && loaded
                    && !self.scripts.entities_loaded
                {
                    return GotoOutcome::NotLoaded;
                }
                if !loaded {
                    GotoOutcome::NotLoaded
                } else if self.find_goto_index(kind, identity).is_some() {
                    GotoOutcome::Selected
                } else {
                    GotoOutcome::NotFound
                }
            }
        }
    }

    /// Item row for an item identity: origin mod pool first,
    /// then base game — never another mod.
    fn find_goto_item(
        &self,
        identity: &GotoIdentity,
        source: &super::PageSource,
    ) -> Option<(Option<usize>, super::ModItem)> {
        let forge = self.forge.as_ref()?;
        let sources: Vec<(Option<usize>, &[super::ModItem])> = match source.mod_index() {
            Some(i) => vec![
                (
                    Some(i),
                    forge.mods.get(i).map_or(&[][..], |m| m.items.as_slice()),
                ),
                (None, forge.game.items.as_slice()),
            ],
            None => vec![(None, forge.game.items.as_slice())],
        };
        sources.into_iter().find_map(|(found_source, items)| {
            items
                .iter()
                .find(|item| match identity {
                    GotoIdentity::ItemId(id) => &item.id == id,
                    GotoIdentity::ItemRow { class, id, path } => {
                        item.entry.class == class
                            && &item.id == id
                            && path
                                .as_ref()
                                .is_none_or(|path| item.path.to_string() == *path)
                    }
                    _ => false,
                })
                .map(|item| (found_source, item.clone()))
        })
    }

    /// Entry index for a file-backed identity in its kind's
    /// loaded list.
    fn find_goto_index(&self, kind: BrowserKind, identity: &GotoIdentity) -> Option<usize> {
        let matches = |inner: &str, origin: &str| match identity {
            GotoIdentity::InnerExact(want) => modforge_core::util::eq_ignore_case(inner, want),
            GotoIdentity::InnerSuffix(want) => {
                modforge_core::util::ends_with_path_suffix_ignore_case(inner, want)
            }
            GotoIdentity::InnerContains(want) => {
                modforge_core::util::contains_ignore_case(inner, want)
            }
            GotoIdentity::FileRow {
                inner: want,
                origin: want_origin,
            } => inner == want && origin == want_origin,
            _ => false,
        };
        match kind {
            BrowserKind::Files => self
                .files
                .entries
                .iter()
                .position(|e| matches(&e.inner, &e.source)),
            BrowserKind::Textures => self
                .textures
                .entries
                .iter()
                .position(|e| matches(&e.inner, &e.source)),
            BrowserKind::Audio => self
                .audio
                .entries
                .iter()
                .position(|e| matches(&e.inner, &e.source)),
            BrowserKind::Materials => self
                .materials
                .entries
                .iter()
                .position(|e| matches(&e.collected.inner, &e.collected.source)),
            BrowserKind::Adb => self
                .adb
                .entries
                .iter()
                .position(|e| matches(&e.collected.inner, &e.collected.source)),
            BrowserKind::Scripts => {
                if modforge_core::util::ends_with_ignore_case(identity.label(), ".ent") {
                    self.scripts
                        .entities
                        .iter()
                        .position(|e| matches(&e.inner, ""))
                } else {
                    self.scripts
                        .scripts
                        .iter()
                        .position(|s| matches(&s.inner, ""))
                }
            }
            BrowserKind::Items | BrowserKind::Storm | BrowserKind::Localization => None,
        }
    }

    /// Select a goto identity known to be present
    /// (`goto_outcome` said Selected).
    fn select_goto(
        &mut self,
        kind: BrowserKind,
        identity: &GotoIdentity,
        source: &super::PageSource,
    ) {
        match identity {
            GotoIdentity::ContainingFile(_) => {}
            GotoIdentity::ItemId(_) | GotoIdentity::ItemRow { .. } => {
                if let Some((found_source, item)) = self.find_goto_item(identity, source) {
                    // The row's own source moves with the
                    // selection (base-game fallback included).
                    self.set_item_source_for(kind, found_source);
                    self.set_selected_item_for(kind, Some(item));
                }
            }
            GotoIdentity::LangKey(key) => {
                self.ensure_lang_entries();
                let row = self
                    .lang_cache
                    .as_ref()
                    .and_then(|(_, entries)| entries.iter().find(|(k, _, _)| k == key).cloned())
                    .or_else(|| {
                        self.forge.as_ref().and_then(|forge| {
                            source_data(forge, source)?
                                .localizations
                                .get(&self.lang_choice())
                                .and_then(|map| map.get(key))
                                .map(|value| (key.clone(), value.clone(), Vec::new()))
                        })
                    });
                if let Some(row) = row {
                    self.set_lang_selected(Some(row));
                }
            }
            _ => {
                let Some(idx) = self.find_goto_index(kind, identity) else {
                    return;
                };
                match kind {
                    BrowserKind::Files => {
                        self.open_file(FilesTarget::Shared, BrowserKind::Files, idx);
                    }
                    BrowserKind::Textures => {
                        self.open_file(FilesTarget::Textures, BrowserKind::Textures, idx);
                    }
                    BrowserKind::Audio | BrowserKind::Adb => {
                        self.select_kind_entry(kind, idx);
                    }
                    BrowserKind::Materials => {
                        self.select_kind_entry(kind, idx);
                        self.materials.material_index = 0;
                    }
                    BrowserKind::Scripts => {
                        if modforge_core::util::ends_with_ignore_case(identity.label(), ".ent") {
                            self.set_scripts_tab(super::ScriptsTab::Entities);
                            self.set_entity_selection(Some(idx));
                            self.scripts.sync_entity_form(idx);
                        } else if self.scripts.dirty {
                            // Selection only: opening would
                            // discard unsaved script edits.
                            self.select_kind_entry(BrowserKind::Scripts, idx);
                        } else {
                            self.scripts_open(idx);
                        }
                    }
                    BrowserKind::Items | BrowserKind::Storm | BrowserKind::Localization => {}
                }
            }
        }
    }

    /// "Load all kinds": every Browser kind for the current
    /// source in one combined job (single-flight spawn_job
    /// would refuse a second). All selectors move to the
    /// current mod/base game; searches, type filters and
    /// selections are cleared. Dirty editors are kept: their
    /// kind's landing warns and keeps the edits (existing
    /// landing guards).
    pub(crate) fn load_all_kinds(&mut self) {
        if self.busy.is_some() {
            self.warn_key("ui_busy", &[]);
            return;
        }
        let source = self.current_source();
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let Some((root, label)) = super::page_source_path(forge, &source) else {
            self.warn("No game directory configured (Settings).".to_owned());
            return;
        };
        let game_dir = forge.user_config.game_dir.clone();
        let config = forge.user_config.clone();
        let mod_index = source.mod_index();
        let mod_id = mod_index
            .and_then(|i| forge.mods.get(i))
            .map(|m| m.id.clone())
            .unwrap_or_default();
        if !mod_id.is_empty()
            && !self.gate_large_load(
                std::slice::from_ref(&mod_id),
                crate::app::LargeLoadAction::LoadAllKinds,
            )
        {
            return;
        }
        let scripts_folder = match &source {
            super::PageSource::Custom(path) => Some(path.clone()),
            super::PageSource::BaseGame => Some(std::path::PathBuf::from(&game_dir)),
            super::PageSource::Mod(_) => Some(root.clone()),
        };
        // Selectors to current source, searches/selections/
        // type filters cleared in every kind state. Current
        // kind stays visited (its cleared filters are on
        // screen); others reapply first-visit presets.
        let current = self.browser.kind;
        for (kind, state) in self.browser.kinds.iter_mut() {
            let pointed = if kind.spec().custom_source {
                source.clone()
            } else {
                super::PageSource::from_mod_index(mod_index)
            };
            state.list.pointed = pointed;
            state.list.pending_source = None;
            state.list.search.clear();
            state.list.type_filter.clear();
            state.list.clear_selection();
            if kind == BrowserKind::Textures {
                "dds,dds.*,tif,tiff".clone_into(&mut state.list.type_filter);
            }
            state.visited = kind == current;
            match &mut state.extra {
                crate::app::KindExtra::Item {
                    type_filter,
                    selected,
                } => {
                    *type_filter = None;
                    *selected = None;
                }
                crate::app::KindExtra::Lang { selected, .. } => *selected = None,
                crate::app::KindExtra::Scripts {
                    source_chosen,
                    entity_selection,
                    entity_index,
                    ..
                } => {
                    *source_chosen = true;
                    *entity_selection = None;
                    *entity_index = None;
                }
                crate::app::KindExtra::None => {}
            }
        }
        self.detail_cache = None;
        for kind in BrowserKind::ALL {
            self.invalidate_filter_cache(kind);
        }
        self.browser.pending_selection = None;
        self.invalidate_previews();

        let scripts_source = self.browser.kinds[BrowserKind::Scripts]
            .list
            .pointed
            .clone();
        let load_game = mod_index.is_none()
            && !matches!(source, super::PageSource::Custom(_))
            && !self.forge.as_ref().is_some_and(|f| f.game_data_loaded);
        // One token per kind in the combined job; a refused
        // spawn restores every superseded token.
        let (files_token, files_prev) = self.files.load_gate.begin(source.clone());
        let (textures_token, textures_prev) = self.textures.load_gate.begin(source.clone());
        let (materials_token, materials_prev) = self.materials.load_gate.begin(source.clone());
        let (adb_token, adb_prev) = self.adb.load_gate.begin(source.clone());
        let (audio_token, audio_prev) = self.audio.load_gate.begin(source.clone());
        let scripts_gate = scripts_folder
            .is_some()
            .then(|| self.scripts.load_gate.begin(scripts_source));
        let scripts_token = scripts_gate.as_ref().map(|(token, _)| token.clone());
        let game_gate = load_game.then(|| self.game_gate.begin(game_dir.clone()));
        let game_token = game_gate.as_ref().map(|(token, _)| token.clone());
        let mut collect = super::KindCollect {
            root,
            label,
            files: Some(files_token),
            textures: Some(textures_token),
            materials: Some(materials_token),
            adb: Some(adb_token),
            audio: Some(audio_token),
            audio_game_dir: matches!(source, super::PageSource::BaseGame)
                .then(|| std::path::PathBuf::from(&game_dir)),
            held: self.held_snapshot(&source),
            scripts: match (scripts_folder, scripts_token) {
                (Some(folder), Some(token)) => Some((token, folder, mod_id.clone(), true)),
                _ => None,
            },
        };
        // Pool kinds ride the mod's full load: a
        // metadata-only mod loads in the same combined job.
        let mut mod_to_load = mod_index
            .and_then(|i| self.forge.as_ref().and_then(|f| f.mods.get(i)))
            .filter(|m| m.is_metadata())
            .cloned();
        if let Some(m) = &mut mod_to_load
            && self.large_load_confirmed.get(&m.id) == Some(&m.load_bytes())
        {
            m.allow_large_load = true;
        }
        if let Some(m) = &mod_to_load {
            self.mod_content_loading.insert(m.id.clone());
        }
        let icon_loading = self.icon_loading();
        let spawned = self.spawn_job("ui_loading", move |tx| {
            if let Some(m) = &mut mod_to_load {
                m.ensure_content_loaded(icon_loading);
                // Held bytes exist only after this load.
                let snap = modforge_core::held_kinds::HeldSnapshot::of(m);
                if !snap.is_empty() {
                    collect.held = Some(snap);
                }
                let _ = tx.send(super::JobMsg::ModContentLoaded {
                    loaded: vec![m.clone()],
                    then: None,
                });
            }
            if let Some(token) = game_token {
                let data = modforge_core::services::Forge::load_game_data_snapshot(&config);
                let _ = tx.send(super::JobMsg::GameDataLoaded(token, Box::new(data), false));
            }
            collect.run(&tx);
        });
        if !spawned {
            if !mod_id.is_empty() {
                self.mod_content_loading.remove(&mod_id);
            }
            // Tokens were cloned into the refused closure;
            // rebuild check tokens from the gates' current
            // state by refusing with the previous ones saved.
            // (begin returned them; the clones above moved.)
            self.files.load_gate.restore_previous(files_prev);
            self.textures.load_gate.restore_previous(textures_prev);
            self.materials.load_gate.restore_previous(materials_prev);
            self.adb.load_gate.restore_previous(adb_prev);
            self.audio.load_gate.restore_previous(audio_prev);
            if let Some((_, prev)) = scripts_gate {
                self.scripts.load_gate.restore_previous(prev);
            }
            if let Some((_, prev)) = game_gate {
                self.game_gate.restore_previous(prev);
            }
        }
    }

    pub(super) fn browser_page(&mut self, ui: &mut egui::Ui) {
        self.apply_pending_selection();
        // Scaffold: header row (title, Load all), single-line
        // note, kind selector row, then list left / detail
        // right (the kind body). Bodies do not repeat the
        // heading; they render controls/status/columns.
        let title = format!(
            "{} — {}",
            self.t("ui_browser"),
            self.t(self.browser.kind.title_key())
        );
        let note = self.browser.kind.spec().note;
        let load_all_label =
            self.queued_load_label(&crate::app::QueuedLoad::AllKinds, "Load all kinds");
        let load_all = page_header_with_action(
            ui,
            &title,
            note,
            &load_all_label,
            "Load every Browser kind for the current mod/base game; selectors move there, searches/filters clear",
        );
        let mut switch: Option<BrowserKind> = None;
        ui.horizontal_wrapped(|ui| {
            for kind in BrowserKind::ALL {
                let label = self.tr(kind.title_key());
                if ui
                    .selectable_label(self.browser.kind == kind, label.as_ref())
                    .clicked()
                {
                    switch = Some(kind);
                }
            }
        });
        if let Some(kind) = switch {
            self.set_browser(kind);
        }
        if load_all {
            self.enqueue_load(crate::app::QueuedLoad::AllKinds);
        }
        ui.add_space(4.0);

        // One list per kind, one detail pane: the kind body
        // renders its typed section plus the raw section.
        let kind = self.browser.kind;
        match kind {
            BrowserKind::Files => self.files_page(ui, FilesTarget::Shared, kind, false),
            BrowserKind::Textures => self.files_page(ui, FilesTarget::Textures, kind, true),
            BrowserKind::Items | BrowserKind::Storm => self.items_page(ui),
            BrowserKind::Localization => self.lang_page(ui),
            BrowserKind::Audio => self.audio_page(ui),
            BrowserKind::Materials => self.materials_page(ui),
            BrowserKind::Adb => self.adb_page(ui),
            BrowserKind::Scripts => self.scripts_page(ui),
        }
    }
}

/// Which typed editor a file belongs to, by extension and
/// (for XML) location. `None` = the Files detail (preview +
/// raw section) is its editor already.
pub(super) fn editor_kind_for(inner: &str, source: &str) -> Option<BrowserKind> {
    // Shared classification home (inventory); the two
    // guards keep this jump's old shape: raster images
    // that are not DDS/TIFF and .flac stay in Files.
    // Source-aware: a bare inner `text_ui.xml` inside
    // `Localization/english_xml.pak` (any casing) is
    // localization, though the inner path alone has no
    // folder to judge by.
    use modforge_core::inventory::ContentKind as Kind;
    let source_file = source.rsplit(['/', '\\']).next().unwrap_or(source);
    let source_stem = source_file
        .get(..source_file.len().saturating_sub(4))
        .filter(|_| {
            source_file
                .get(source_file.len().saturating_sub(4)..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(".pak"))
        })
        .unwrap_or(source_file);
    let lang_stem = source_stem
        .to_lowercase()
        .strip_suffix("_xml")
        .map(str::to_owned)
        .unwrap_or_else(|| source_stem.to_owned());
    let in_localization_pak = source
        .split(['/', '\\'])
        .next()
        .is_some_and(|top| top.eq_ignore_ascii_case("Localization"))
        || modforge_core::language::Language::from_any(&lang_stem).is_some();
    let dest;
    let classify_as =
        if in_localization_pak && modforge_core::util::ends_with_ignore_case(inner, ".xml") {
            dest = format!("Localization/{inner}");
            &dest
        } else {
            inner
        };
    match modforge_core::inventory::classify_content(classify_as) {
        Kind::Texture | Kind::Icon if modforge_core::files::is_texture_file(inner) => {
            Some(BrowserKind::Textures)
        }
        Kind::Script | Kind::Entity => Some(BrowserKind::Scripts),
        Kind::Material => Some(BrowserKind::Materials),
        Kind::Adb => Some(BrowserKind::Adb),
        Kind::Audio if !modforge_core::util::ends_with_ignore_case(inner, ".flac") => {
            Some(BrowserKind::Audio)
        }
        Kind::Localization => Some(BrowserKind::Localization),
        Kind::Storm => Some(BrowserKind::Storm),
        Kind::TableXml => Some(BrowserKind::Items),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
