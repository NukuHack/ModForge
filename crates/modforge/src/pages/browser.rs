//! Unified Browser page: one sidebar entry over the Files,
//! Items, Storm, Localization, Textures, Audio, Materials,
//! ADB and Scripts kinds. The Specific view embeds the kind's
//! own page body unchanged; the Generic view is the Files page
//! with a type-filter preset for the kind, giving every kind
//! the XML tree editor / text / hex paging / clone / extract /
//! save / save-as / copy path. Switching kind or view only
//! moves filter presets — loaded data and dirty edits persist
//! in their own state, and nothing loads by itself (each
//! body's Load button stays the deliberate trigger). The KCD
//! Texture Exporter/Importer page stays separate; Textures
//! here is browse/preview/clone/convert-to-PNG.

use super::{
    page_header_with_action, App, BrowserKind, BrowserView, FilesTarget, ListSlot, ACCENT, SURFACE,
    TEXT, TITLEBAR,
};

impl App {
    /// Navigate a clickable relation to its Browser kind.
    /// Presets search/selection only: when the target kind is
    /// not loaded, its Load button is the deliberate next
    /// click (no autoload). When loaded, the matching row is
    /// selected (detail loads on a worker where applicable).
    pub(crate) fn open_relation(&mut self, link: &super::AttrLink) {
        use super::AttrLink;
        let basename = |p: &str| p.rsplit(['/', '\\']).next().unwrap_or(p).to_owned();
        let origin = super::PageSource::from_mod_index(self.item_source());
        match link {
            AttrLink::Item(id) => {
                self.set_browser(BrowserKind::Items, BrowserView::Specific);
                id.clone_into(&mut self.browser.kinds[BrowserKind::Items].list.search);
                self.filter_cache = None;
                if let Some((source, item)) = self.item_by_id(id) {
                    self.select_item_from(source, item);
                }
            }
            AttrLink::Localization(key) => {
                let source = self.item_source();
                self.set_lang_source(source);
                key.clone_into(&mut self.browser.kinds[BrowserKind::Localization].list.search);
                self.set_lang_selected(None);
                self.lang_filtered = None;
                self.set_browser(BrowserKind::Localization, BrowserView::Specific);
            }
            AttrLink::Texture(icon) => {
                self.set_browser(BrowserKind::Textures, BrowserView::Specific);
                {
                    let list = &mut self.browser.kinds[BrowserKind::Textures].list;
                    list.pointed = origin;
                    list.search = basename(icon);
                    "dds,dds.*".clone_into(&mut list.type_filter);
                };
                self.textures.filter_cache = None;
                self.textures.type_cache = None;
                if self.kind_load_state(BrowserKind::Textures).is_loaded() {
                    let needle = basename(icon);
                    let stem = needle
                        .strip_suffix(".dds")
                        .or_else(|| needle.strip_suffix(".DDS"))
                        .unwrap_or(&needle);
                    let found =
                        self.textures.entries.iter().position(|e| {
                            modforge_core::util::contains_ignore_case(&e.inner, stem)
                        });
                    if let Some(idx) = found {
                        self.open_file(
                            FilesTarget::Textures,
                            BrowserKind::Textures,
                            ListSlot::List,
                            idx,
                        );
                    }
                }
            }
            AttrLink::File(path) => {
                self.set_browser(BrowserKind::Files, BrowserView::Generic);
                {
                    let list = &mut self.browser.kinds[BrowserKind::Files].list;
                    list.pointed = origin;
                    list.search = basename(path);
                    list.type_filter.clear();
                };
                self.files.filter_cache = None;
                self.files.type_cache = None;
                if self.kind_load_state(BrowserKind::Files).is_loaded() {
                    let needle = path.replace('\\', "/");
                    let found = self.files.entries.iter().position(|e| {
                        modforge_core::util::ends_with_ignore_case(
                            &e.inner.replace('\\', "/"),
                            &needle,
                        )
                    });
                    if let Some(idx) = found {
                        self.open_file(
                            FilesTarget::Shared,
                            BrowserKind::Files,
                            ListSlot::List,
                            idx,
                        );
                    }
                }
            }
            AttrLink::Audio(name) => {
                self.set_browser(BrowserKind::Audio, BrowserView::Specific);
                {
                    let list = &mut self.browser.kinds[BrowserKind::Audio].list;
                    list.pointed = origin;
                    list.search = basename(name);
                };
                self.audio.filter_cache = None;
                if self.kind_load_state(BrowserKind::Audio).is_loaded() {
                    let needle = basename(name);
                    if let Some(idx) =
                        self.audio.entries.iter().position(|e| {
                            modforge_core::util::contains_ignore_case(&e.inner, &needle)
                        })
                    {
                        self.select_kind_entry(BrowserKind::Audio, idx);
                    }
                }
            }
            AttrLink::Script(name) => {
                self.set_browser(BrowserKind::Scripts, BrowserView::Specific);
                basename(name)
                    .clone_into(&mut self.browser.kinds[BrowserKind::Scripts].list.search);
                self.set_scripts_pointed(origin);
            }
            AttrLink::Material(path) => {
                self.set_browser(BrowserKind::Materials, BrowserView::Specific);
                {
                    let list = &mut self.browser.kinds[BrowserKind::Materials].list;
                    list.pointed = origin;
                    list.search = basename(path);
                };
                self.materials.filter_cache = None;
                if self.kind_load_state(BrowserKind::Materials).is_loaded() {
                    let needle = basename(path);
                    if let Some(idx) = self.materials.entries.iter().position(|e| {
                        modforge_core::util::contains_ignore_case(&e.collected.inner, &needle)
                    }) {
                        self.select_kind_entry(BrowserKind::Materials, idx);
                        self.materials.material_index = 0;
                    }
                }
            }
            AttrLink::Adb(name) => {
                self.set_browser(BrowserKind::Adb, BrowserView::Specific);
                {
                    let list = &mut self.browser.kinds[BrowserKind::Adb].list;
                    list.pointed = origin;
                    list.search = basename(name);
                };
                self.adb.filter_cache = None;
                if self.kind_load_state(BrowserKind::Adb).is_loaded() {
                    let needle = basename(name);
                    if let Some(idx) = self.adb.entries.iter().position(|e| {
                        modforge_core::util::contains_ignore_case(&e.collected.inner, &needle)
                    }) {
                        self.select_kind_entry(BrowserKind::Adb, idx);
                    }
                }
            }
            AttrLink::Unresolved => {}
        }
        self.page = crate::app::Page::Browser;
        self.record_nav();
    }

    /// Source the current kind is pointed at (selector value,
    /// loaded or not): the anchor for Load-all and jumps.
    fn current_source(&self) -> super::PageSource {
        self.browser.current().list.pointed.clone()
    }

    /// Jump from a Files row to its Specific editor: same
    /// source, search preset to the file, selected when the
    /// kind is loaded — otherwise that kind loads now (the
    /// click is the deliberate trigger) and the selection
    /// lands with it via `pending_jump`.
    pub(super) fn open_specific(&mut self, entry: &modforge_core::files::IndexedFile) {
        let Some(kind) = specific_kind_for(&entry.inner) else {
            return;
        };
        let source = self.current_source();
        let inner = entry.inner.clone();
        let basename = inner.rsplit('/').next().unwrap_or(&inner).to_owned();
        self.set_browser(kind, BrowserView::Specific);
        self.page = crate::app::Page::Browser;
        // Selectors/search after the switch: set_browser
        // restores the kind's saved state, presets must win.
        {
            let list = &mut self.browser.kinds[kind].list;
            list.pointed = match kind {
                BrowserKind::Items
                | BrowserKind::Storm
                | BrowserKind::Localization
                | BrowserKind::Scripts => super::PageSource::from_mod_index(source.mod_index()),
                _ => source.clone(),
            };
            match kind {
                BrowserKind::Textures => {
                    list.search = basename;
                    "dds,dds.*".clone_into(&mut list.type_filter);
                }
                BrowserKind::Localization => list.search.clear(),
                BrowserKind::Files => {}
                _ => list.search = basename,
            }
        }
        match kind {
            BrowserKind::Textures => {
                self.textures.filter_cache = None;
                self.textures.type_cache = None;
            }
            BrowserKind::Audio => self.audio.filter_cache = None,
            BrowserKind::Materials => self.materials.filter_cache = None,
            BrowserKind::Adb => self.adb.filter_cache = None,
            BrowserKind::Scripts => {
                self.scripts.filtered_cache = None;
                let tab = if modforge_core::util::ends_with_ignore_case(&inner, ".ent") {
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
            BrowserKind::Items | BrowserKind::Storm => self.filter_cache = None,
            BrowserKind::Localization => self.lang_filtered = None,
            BrowserKind::Files => {}
        }
        self.browser.pending_jump = Some((kind, inner));
        self.apply_pending_jump();
        // Not loaded for this source: load just that kind.
        if self.browser.pending_jump.is_some() {
            match kind {
                BrowserKind::Textures => {
                    self.load_files_source(
                        FilesTarget::Textures,
                        BrowserKind::Textures,
                        ListSlot::List,
                        &source,
                    );
                }
                BrowserKind::Audio => self.load_audio_source(&source),
                BrowserKind::Materials => self.load_materials_source(&source),
                BrowserKind::Adb => self.load_adb_source(&source),
                BrowserKind::Scripts => {
                    self.scripts_reload();
                }
                BrowserKind::Items | BrowserKind::Storm | BrowserKind::Localization
                    if source.mod_index().is_none() =>
                {
                    self.load_game_data_async();
                }
                _ => {}
            }
        }
        self.record_nav();
    }

    /// Select the pending jump target once its kind has the
    /// data; called every Browser frame, no-op otherwise.
    pub(crate) fn apply_pending_jump(&mut self) {
        let Some((kind, inner)) = self.browser.pending_jump.clone() else {
            return;
        };
        // Never select a namesake from another source: the
        // pointed source must be the loaded one first.
        let loaded = self.kind_load_state(kind).is_loaded();
        let found = match kind {
            BrowserKind::Textures => {
                if loaded {
                    if let Some(idx) = self
                        .textures
                        .entries
                        .iter()
                        .position(|e| modforge_core::util::eq_ignore_case(&e.inner, &inner))
                    {
                        self.open_file(
                            FilesTarget::Textures,
                            BrowserKind::Textures,
                            ListSlot::List,
                            idx,
                        );
                    }
                    true
                } else {
                    false
                }
            }
            BrowserKind::Audio => {
                if loaded {
                    if let Some(idx) = self
                        .audio
                        .entries
                        .iter()
                        .position(|e| modforge_core::util::eq_ignore_case(&e.inner, &inner))
                    {
                        self.select_kind_entry(BrowserKind::Audio, idx);
                    }
                    true
                } else {
                    false
                }
            }
            BrowserKind::Materials => {
                if loaded {
                    if let Some(idx) = self.materials.entries.iter().position(|e| {
                        modforge_core::util::eq_ignore_case(&e.collected.inner, &inner)
                    }) {
                        self.select_kind_entry(BrowserKind::Materials, idx);
                        self.materials.material_index = 0;
                    }
                    true
                } else {
                    false
                }
            }
            BrowserKind::Adb => {
                if loaded {
                    if let Some(idx) = self.adb.entries.iter().position(|e| {
                        modforge_core::util::eq_ignore_case(&e.collected.inner, &inner)
                    }) {
                        self.select_kind_entry(BrowserKind::Adb, idx);
                    }
                    true
                } else {
                    false
                }
            }
            BrowserKind::Scripts => {
                if !loaded {
                    false
                } else if modforge_core::util::ends_with_ignore_case(&inner, ".ent") {
                    if self.scripts.entities_loaded {
                        if let Some(idx) = self
                            .scripts
                            .entities
                            .iter()
                            .position(|e| modforge_core::util::eq_ignore_case(&e.inner, &inner))
                        {
                            self.set_entity_selection(Some(idx));
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    if let Some(idx) = self
                        .scripts
                        .scripts
                        .iter()
                        .position(|s| modforge_core::util::eq_ignore_case(&s.inner, &inner))
                    {
                        if self.scripts.dirty {
                            self.select_kind_entry(BrowserKind::Scripts, idx);
                        } else {
                            self.scripts_open(idx);
                        }
                    }
                    true
                }
            }
            BrowserKind::Items
            | BrowserKind::Storm
            | BrowserKind::Localization
            | BrowserKind::Files => true,
        };
        if found {
            self.browser.pending_jump = None;
        }
    }

    /// "Load all kinds": every Browser kind for the current
    /// source in one combined job (single-flight spawn_job
    /// would refuse a second). All selectors move to the
    /// current mod/base game; searches, type filters and
    /// selections are cleared. Dirty editors are kept: their
    /// kind's landing warns and keeps the edits (existing
    /// landing guards).
    pub(super) fn load_all_kinds(&mut self) {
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
            let pointed = if kind.spec().sources.custom {
                source.clone()
            } else {
                super::PageSource::from_mod_index(mod_index)
            };
            for list in [&mut state.list, &mut state.generic] {
                list.pointed = pointed.clone();
                list.pending_source = None;
                list.search.clear();
                list.type_filter.clear();
                list.clear_selection();
            }
            if kind == BrowserKind::Textures {
                "dds,dds.*".clone_into(&mut state.list.type_filter);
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
        self.filter_cache = None;
        self.detail_cache = None;
        self.lang_filtered = None;
        for state in [&mut self.files, &mut self.textures] {
            state.filter_cache = None;
            state.type_cache = None;
        }
        self.audio.filter_cache = None;
        self.materials.filter_cache = None;
        self.adb.filter_cache = None;
        self.scripts.filtered_cache = None;
        self.browser.pending_jump = None;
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
        let (audio_token, audio_prev) = self.audio.load_gate.begin(source);
        let scripts_gate = scripts_folder
            .is_some()
            .then(|| self.scripts.load_gate.begin(scripts_source));
        let scripts_token = scripts_gate.as_ref().map(|(token, _)| token.clone());
        let game_gate = load_game.then(|| self.game_gate.begin(game_dir.clone()));
        let game_token = game_gate.as_ref().map(|(token, _)| token.clone());
        let spawned = self.spawn_job("ui_loading", move |tx| {
            use super::JobMsg;
            if let Some(token) = game_token {
                let data = modforge_core::services::Forge::load_game_data_snapshot(&config);
                let _ = tx.send(JobMsg::GameDataLoaded(token, Box::new(data), false));
            }
            let (entries, skipped) = modforge_core::files::collect_file_index(&root);
            let _ = tx.send(JobMsg::FilesLoaded(
                FilesTarget::Shared,
                files_token,
                label.clone(),
                entries.clone(),
                skipped,
                None,
            ));
            let _ = tx.send(JobMsg::FilesLoaded(
                FilesTarget::Textures,
                textures_token,
                label.clone(),
                entries,
                skipped,
                None,
            ));
            let (mats, skipped) = modforge_core::material::collect_materials(&root);
            let _ = tx.send(JobMsg::MaterialsLoaded(
                materials_token,
                label.clone(),
                mats.into_iter()
                    .map(super::MaterialEntryState::new)
                    .collect(),
                skipped,
                None,
            ));
            let (adbs, skipped) = modforge_core::adb::collect_adbs(&root);
            let _ = tx.send(JobMsg::AdbLoaded(
                adb_token,
                label.clone(),
                adbs.into_iter().map(super::AdbEntryState::new).collect(),
                skipped,
                None,
            ));
            let (audio, skipped) = modforge_core::audio::collect_audio(&root);
            let _ = tx.send(JobMsg::AudioLoaded(audio_token, label, audio, skipped));
            if let (Some(folder), Some(token)) = (scripts_folder, scripts_token) {
                let payload =
                    super::scripts::collect_scripts_payload(&folder, token, &mod_id, true);
                let _ = tx.send(JobMsg::ScriptsLoaded(Box::new(payload)));
            }
        });
        if !spawned {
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
        self.apply_pending_jump();
        // Scaffold: header row (title, Load all), single-line
        // note, kind/toggle selector row, then list left /
        // detail right (the kind body). Bodies do not repeat
        // the heading; they render controls/status/columns.
        let title = format!(
            "{} — {}",
            self.t("ui_browser"),
            self.t(self.browser.kind.title_key())
        );
        let note = if self.browser.view == BrowserView::Generic
            && !self.browser.kind.spec().has_raw_section
        {
            "Generic file view: XML tree editor, text, hex paging, clone/extract."
        } else {
            self.browser.kind.spec().note
        };
        // Scaffold header owned here: title + note + Load-all
        // on the header row; kind bodies render only their
        // controls row, status line and list/detail columns.
        let load_all = page_header_with_action(
            ui,
            &title,
            note,
            "Load all kinds",
            "Load every Browser kind for the current mod/base game; selectors move there, searches/filters clear",
        );
        // Kind selector row + big Specific/Generic toggle.
        let mut switch: Option<(BrowserKind, BrowserView)> = None;
        ui.horizontal_wrapped(|ui| {
            for kind in BrowserKind::ALL {
                let label = self.tr(kind.title_key());
                if ui
                    .selectable_label(self.browser.kind == kind, label.as_ref())
                    .clicked()
                {
                    switch = Some((kind, self.browser.view));
                }
            }
            ui.separator();
            for (view, key) in [
                (BrowserView::Specific, "ui_browser_specific"),
                (BrowserView::Generic, "ui_browser_generic"),
            ] {
                let selected = self.browser.view == view;
                let label = self.tr(key);
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new(label.as_ref())
                                .size(15.0)
                                .strong()
                                .color(if selected { TITLEBAR } else { TEXT }),
                        )
                        .fill(if selected { ACCENT } else { SURFACE })
                        .min_size(egui::vec2(110.0, 30.0)),
                    )
                    .clicked()
                {
                    switch = Some((self.browser.kind, view));
                }
            }
        });
        if let Some((kind, view)) = switch {
            self.set_browser(kind, view);
        }
        if load_all {
            self.load_all_kinds();
        }
        ui.add_space(4.0);

        // Specific/Generic changes only the right side: for
        // file-backed kinds the kind body renders its own
        // list either way and swaps just the detail. Items/
        // Storm/Localization rows are not files, so their
        // Generic view is the Files list preset to table/lang
        // XML (containing file), documented in GUIDE.
        let generic = self.browser.view == BrowserView::Generic;
        let kind = self.browser.kind;
        match kind {
            BrowserKind::Textures => {
                self.files_page(ui, FilesTarget::Textures, kind, ListSlot::List, !generic);
            }
            BrowserKind::Audio => self.audio_page(ui, generic),
            BrowserKind::Materials => self.materials_page(ui, generic),
            BrowserKind::Adb => self.adb_page(ui, generic),
            BrowserKind::Scripts => self.scripts_page(ui, generic),
            BrowserKind::Items | BrowserKind::Storm if !generic => self.items_page(ui),
            BrowserKind::Localization if !generic => self.lang_page(ui),
            BrowserKind::Files => {
                self.files_page(ui, FilesTarget::Shared, kind, ListSlot::List, false);
            }
            _ => self.files_page(ui, FilesTarget::Shared, kind, ListSlot::Generic, false),
        }
    }
}

/// Which Specific editor a file belongs to, by extension and
/// (for XML) location. `None` = Generic Files view is its
/// editor already.
pub(super) fn specific_kind_for(inner: &str) -> Option<BrowserKind> {
    let lower = inner.replace('\\', "/").to_lowercase();
    if modforge_core::files::split_dds_base(&lower).is_some() {
        return Some(BrowserKind::Textures);
    }
    let ext = lower.rsplit('.').next().unwrap_or_default();
    Some(match ext {
        "lua" | "ent" => BrowserKind::Scripts,
        "mtl" => BrowserKind::Materials,
        "adb" => BrowserKind::Adb,
        "ogg" | "wav" | "bank" | "fsb" | "mp3" => BrowserKind::Audio,
        "xml" | "tbl" if lower.contains("localization/") || lower.contains("/lang/") => {
            BrowserKind::Localization
        }
        "xml" | "tbl" if lower.contains("storm") => BrowserKind::Storm,
        "xml" | "tbl" if lower.contains("libs/tables/") => BrowserKind::Items,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{specific_kind_for, BrowserKind, BrowserView};

    #[test]
    fn specific_kind_classification() {
        let cases = [
            ("Libs/UI/Textures/Icons/x.dds", Some(BrowserKind::Textures)),
            ("a/b.dds.1", Some(BrowserKind::Textures)),
            ("Scripts/Mods/m.lua", Some(BrowserKind::Scripts)),
            ("Entities/e.ent", Some(BrowserKind::Scripts)),
            ("Objects/x.mtl", Some(BrowserKind::Materials)),
            ("Animations/x.adb", Some(BrowserKind::Adb)),
            ("Music/x.ogg", Some(BrowserKind::Audio)),
            ("Libs/Tables/item/food.xml", Some(BrowserKind::Items)),
            ("Libs/Storm/storm.xml", Some(BrowserKind::Storm)),
            (
                "Localization/English/text.xml",
                Some(BrowserKind::Localization),
            ),
            ("Objects/model.cgf", None),
            ("readme.txt", None),
        ];
        for (path, want) in cases {
            assert_eq!(specific_kind_for(path), want, "{path}");
        }
    }
    #[test]
    fn ctrl_f_targets_the_list_actually_shown() {
        // File-backed kinds keep their own list in Generic;
        // row kinds land in the Files list there.
        for (kind, specific, generic) in [
            (BrowserKind::Files, "files_search", "files_search"),
            (BrowserKind::Items, "item_search", "files_search"),
            (BrowserKind::Storm, "item_search", "files_search"),
            (BrowserKind::Localization, "lang_search", "files_search"),
            (BrowserKind::Textures, "files_search", "files_search"),
            (BrowserKind::Audio, "audio_search", "audio_search"),
            (
                BrowserKind::Materials,
                "materials_search",
                "materials_search",
            ),
            (BrowserKind::Adb, "adb_search", "adb_search"),
            (BrowserKind::Scripts, "scripts_search", "scripts_search"),
        ] {
            assert_eq!(kind.search_id(BrowserView::Specific), specific, "{kind:?}");
            assert_eq!(kind.search_id(BrowserView::Generic), generic, "{kind:?}");
        }
    }
}
