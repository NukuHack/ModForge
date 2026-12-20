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
    page_header_with_action, App, BrowserKind, BrowserView, ACCENT, SURFACE, TEXT, TITLEBAR,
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
        // Relations originate from the item's source: the
        // target kind's selector moves there too, and rows
        // auto-select only when that source is the loaded
        // one (never a base-game namesake for a mod item).
        let origin = super::PageSource::from_mod_index(self.item_source);
        match link {
            AttrLink::Item(id) => {
                self.set_browser(BrowserKind::Items, BrowserView::Specific);
                id.clone_into(&mut self.item_search);
                self.filter_cache = None;
                if let Some((source, item)) = self.item_by_id(id) {
                    self.select_item_from(source, item);
                }
            }
            AttrLink::Localization(key) => {
                self.lang_source = self.item_source;
                key.clone_into(&mut self.lang_search);
                self.lang_selected = None;
                self.lang_filtered = None;
                self.set_browser(BrowserKind::Localization, BrowserView::Specific);
            }
            AttrLink::Texture(icon) => {
                let source = origin;
                self.set_browser(BrowserKind::Textures, BrowserView::Specific);
                self.textures.source = source.clone();
                self.textures.search = basename(icon);
                "dds,dds.*".clone_into(&mut self.textures.type_filter);
                self.textures.filter_cache = None;
                if self.textures.loaded_source.as_ref() == Some(&source) {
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
                        self.with_textures_state(|app| app.open_file(idx));
                    }
                }
            }
            AttrLink::File(path) => {
                self.set_browser(BrowserKind::Files, BrowserView::Generic);
                self.files.source = origin.clone();
                self.files.search = basename(path);
                self.files.type_filter.clear();
                self.files.filter_cache = None;
                if self.files.loaded_source.as_ref() == Some(&origin) {
                    let needle = path.replace('\\', "/");
                    let found = self.files.entries.iter().position(|e| {
                        modforge_core::util::ends_with_ignore_case(
                            &e.inner.replace('\\', "/"),
                            &needle,
                        )
                    });
                    if let Some(idx) = found {
                        self.open_file(idx);
                    }
                }
            }
            AttrLink::Audio(name) => {
                self.audio.search = basename(name);
                self.audio.filter_cache = None;
                self.set_browser(BrowserKind::Audio, BrowserView::Specific);
                self.audio.source = origin.clone();
                if self.audio.loaded_source.as_ref() == Some(&origin) {
                    let needle = basename(name);
                    self.audio.selected =
                        self.audio.entries.iter().position(|e| {
                            modforge_core::util::contains_ignore_case(&e.inner, &needle)
                        });
                }
            }
            AttrLink::Script(name) => {
                self.scripts.search = basename(name);
                self.set_browser(BrowserKind::Scripts, BrowserView::Specific);
                self.scripts.source = super::ScriptsSource::from_mod_index(self.item_source);
                self.scripts.loaded = self.scripts.loaded_source == Some(self.scripts.source);
            }
            AttrLink::Material(path) => {
                self.materials.search = basename(path);
                self.materials.filter_cache = None;
                self.set_browser(BrowserKind::Materials, BrowserView::Specific);
                self.materials.source = origin.clone();
                if self.materials.loaded_source.as_ref() == Some(&origin) {
                    let needle = basename(path);
                    self.materials.selected = self.materials.entries.iter().position(|e| {
                        modforge_core::util::contains_ignore_case(&e.collected.inner, &needle)
                    });
                }
            }
            AttrLink::Adb(name) => {
                self.adb.search = basename(name);
                self.adb.filter_cache = None;
                self.set_browser(BrowserKind::Adb, BrowserView::Specific);
                self.adb.source = origin.clone();
                if self.adb.loaded_source.as_ref() == Some(&origin) {
                    let needle = basename(name);
                    self.adb.selected = self.adb.entries.iter().position(|e| {
                        modforge_core::util::contains_ignore_case(&e.collected.inner, &needle)
                    });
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
        match self.browser.kind {
            BrowserKind::Files => self.files.source.clone(),
            BrowserKind::Textures => self.textures.source.clone(),
            BrowserKind::Audio => self.audio.source.clone(),
            BrowserKind::Materials => self.materials.source.clone(),
            BrowserKind::Adb => self.adb.source.clone(),
            BrowserKind::Items | BrowserKind::Storm => {
                super::PageSource::from_mod_index(self.item_source)
            }
            BrowserKind::Localization => super::PageSource::from_mod_index(self.lang_source),
            BrowserKind::Scripts => {
                super::PageSource::from_mod_index(self.scripts.source.mod_index())
            }
        }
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
        match kind {
            BrowserKind::Textures => {
                self.textures.source = source.clone();
                self.textures.search = basename;
                "dds,dds.*".clone_into(&mut self.textures.type_filter);
                self.textures.filter_cache = None;
                self.textures.type_cache = None;
            }
            BrowserKind::Audio => {
                self.audio.source = source.clone();
                self.audio.search = basename;
                self.audio.filter_cache = None;
            }
            BrowserKind::Materials => {
                self.materials.source = source.clone();
                self.materials.search = basename;
                self.materials.filter_cache = None;
            }
            BrowserKind::Adb => {
                self.adb.source = source.clone();
                self.adb.search = basename;
                self.adb.filter_cache = None;
            }
            BrowserKind::Scripts => {
                self.scripts.source = super::ScriptsSource::from_mod_index(source.mod_index());
                self.scripts.search = basename;
                self.scripts.filtered_cache = None;
                self.scripts.tab = if modforge_core::util::ends_with_ignore_case(&inner, ".ent") {
                    super::ScriptsTab::Entities
                } else {
                    super::ScriptsTab::Scripts
                };
            }
            BrowserKind::Items | BrowserKind::Storm => {
                self.item_source = source.mod_index();
                self.item_search = basename;
                self.filter_cache = None;
            }
            BrowserKind::Localization => {
                self.lang_source = source.mod_index();
                self.lang_search.clear();
                self.lang_filtered = None;
            }
            BrowserKind::Files => {}
        }
        self.browser.pending_jump = Some((kind, inner));
        self.apply_pending_jump();
        // Not loaded for this source: load just that kind.
        if self.browser.pending_jump.is_some() {
            match kind {
                BrowserKind::Textures => {
                    let s = source.clone();
                    self.with_textures_state(|app| app.load_files_source(&s));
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
        // No per-entry to_lowercase(): this runs every frame
        // while a jump waits for its kind to load, over lists
        // that can hold tens of thousands of entries.
        let found = match kind {
            BrowserKind::Textures => {
                if self.textures.loaded_source.as_ref() == Some(&self.textures.source) {
                    match self
                        .textures
                        .entries
                        .iter()
                        .position(|e| modforge_core::util::eq_ignore_case(&e.inner, &inner))
                    {
                        Some(idx) => {
                            self.with_textures_state(|app| app.open_file(idx));
                            true
                        }
                        None => true,
                    }
                } else {
                    false
                }
            }
            BrowserKind::Audio => match self
                .audio
                .entries
                .iter()
                .position(|e| modforge_core::util::eq_ignore_case(&e.inner, &inner))
            {
                Some(idx) => {
                    self.audio.selected = Some(idx);
                    true
                }
                None => self.audio.loaded_source.as_ref() == Some(&self.audio.source),
            },
            BrowserKind::Materials => match self
                .materials
                .entries
                .iter()
                .position(|e| modforge_core::util::eq_ignore_case(&e.collected.inner, &inner))
            {
                Some(idx) => {
                    self.materials.selected = Some(idx);
                    self.materials.material_index = 0;
                    true
                }
                None => self.materials.loaded_source.as_ref() == Some(&self.materials.source),
            },
            BrowserKind::Adb => match self
                .adb
                .entries
                .iter()
                .position(|e| modforge_core::util::eq_ignore_case(&e.collected.inner, &inner))
            {
                Some(idx) => {
                    self.adb.selected = Some(idx);
                    true
                }
                None => self.adb.loaded_source.as_ref() == Some(&self.adb.source),
            },
            BrowserKind::Scripts => {
                if modforge_core::util::ends_with_ignore_case(&inner, ".ent") {
                    match self
                        .scripts
                        .entities
                        .iter()
                        .position(|e| modforge_core::util::eq_ignore_case(&e.inner, &inner))
                    {
                        Some(idx) => {
                            self.scripts.entity_selected = Some(idx);
                            true
                        }
                        None => {
                            self.scripts.entities_loaded
                                && self.scripts.loaded_source == Some(self.scripts.source)
                        }
                    }
                } else {
                    match self
                        .scripts
                        .scripts
                        .iter()
                        .position(|s| modforge_core::util::eq_ignore_case(&s.inner, &inner))
                    {
                        Some(idx) => {
                            if self.scripts.dirty {
                                self.scripts.selected = Some(idx);
                            } else {
                                self.scripts_open(idx);
                            }
                            true
                        }
                        None => {
                            self.scripts.loaded
                                && self.scripts.loaded_source == Some(self.scripts.source)
                        }
                    }
                }
            }
            // Table/lang files: the kind is the destination,
            // search preset already narrows to the file.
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
        // Selectors to current source, filters cleared.
        self.item_source = mod_index;
        self.lang_source = mod_index;
        self.item_search.clear();
        self.item_type_filter = None;
        self.filter_cache = None;
        self.detail_cache = None;
        self.selected_item = None;
        self.lang_search.clear();
        self.lang_filtered = None;
        self.lang_selected = None;
        for state in [&mut self.files, &mut self.textures] {
            state.source = source.clone();
            state.search.clear();
            state.selected = None;
            state.filter_cache = None;
            state.type_cache = None;
        }
        self.files.type_filter.clear();
        "dds,dds.*".clone_into(&mut self.textures.type_filter);
        self.audio.source = source.clone();
        self.audio.search.clear();
        self.audio.selected = None;
        self.audio.filter_cache = None;
        self.materials.source = source.clone();
        self.materials.search.clear();
        self.materials.selected = None;
        self.materials.filter_cache = None;
        self.adb.source = source.clone();
        self.adb.search.clear();
        self.adb.selected = None;
        self.adb.filter_cache = None;
        self.scripts.source = super::ScriptsSource::from_mod_index(mod_index);
        self.scripts.search.clear();
        self.scripts.filtered_cache = None;
        self.scripts.selected = None;
        self.browser.file_states = Default::default();
        self.browser.item_states = Default::default();
        self.browser.pending_jump = None;
        self.invalidate_previews();

        let scripts_source = self.scripts.source;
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
                false,
                files_token,
                label.clone(),
                entries.clone(),
                skipped,
                None,
            ));
            let _ = tx.send(JobMsg::FilesLoaded(
                true,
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
        let note = match (self.browser.kind, self.browser.view) {
            (_, BrowserView::Generic) => {
                "Generic file view: XML tree editor, text, hex paging, clone/extract."
            }
            (BrowserKind::Files, _) => {
                "Every file in the paks; preview, edit XML, clone into a mod."
            }
            (BrowserKind::Items, _) => {
                "Items, perks, buffs and table rows; references are clickable."
            }
            (BrowserKind::Storm, _) => "STORM documents; opening a row reaches the STORM editor.",
            (BrowserKind::Localization, _) => {
                "Localization keys; related rows jump to their items."
            }
            (BrowserKind::Textures, _) => {
                "DDS textures with split-set preview; clone carries the whole set."
            }
            (BrowserKind::Audio, _) => "Browse and play audio; waveform seek, Space pauses.",
            (BrowserKind::Materials, _) => "Browse and edit .mtl materials.",
            (BrowserKind::Adb, _) => "Browse and edit .adb Mannequin animation databases.",
            (BrowserKind::Scripts, _) => "Browse and edit Lua scripts and .ent entities.",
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
        match self.browser.kind {
            BrowserKind::Textures => {
                // Own index/state, independent of Files: swap
                // it into the Files body for this render.
                self.with_textures_state(|app| app.files_page(ui, !generic));
            }
            BrowserKind::Audio => self.audio_page(ui, generic),
            BrowserKind::Materials => self.materials_page(ui, generic),
            BrowserKind::Adb => self.adb_page(ui, generic),
            BrowserKind::Scripts => self.scripts_page(ui, generic),
            BrowserKind::Items | BrowserKind::Storm if !generic => self.items_page(ui),
            BrowserKind::Localization if !generic => self.lang_page(ui),
            // Files kind and row kinds' Generic view: the
            // Files list body.
            _ => {
                self.files_page(ui, false);
            }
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
