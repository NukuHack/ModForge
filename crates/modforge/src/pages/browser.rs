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

use super::{page_header, App, BrowserKind, BrowserView, ACCENT, SURFACE, TEXT, TITLEBAR};

impl App {
    /// Navigate a clickable relation to its Browser kind.
    /// Presets search/selection only: when the target kind is
    /// not loaded, its Load button is the deliberate next
    /// click (no autoload). When loaded, the matching row is
    /// selected (detail loads on a worker where applicable).
    pub(super) fn open_relation(&mut self, link: &super::AttrLink) {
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

    pub(super) fn browser_page(&mut self, ui: &mut egui::Ui) {
        // Items layout: title, single-line note, then the
        // kind/toggle selector row, then list left / detail
        // right (the kind body). Bodies do not repeat the
        // heading inside Browser (see App::kind_header).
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
        page_header(ui, &title, note);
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
        ui.add_space(4.0);

        // Specific/Generic changes only the right side: for
        // file-backed kinds the kind body renders its own
        // list either way and swaps just the detail. Items/
        // Storm/Localization rows are not files, so their
        // Generic view is the Files list preset to table/lang
        // XML (containing file), documented in GUIDE.
        let generic = self.browser.view == BrowserView::Generic;
        match self.browser.kind {
            BrowserKind::Files => {
                let title = self.t("ui_files");
                self.files_page(ui, &title, false);
            }
            BrowserKind::Textures => {
                // Own index/state, independent of Files: swap
                // it into the Files body for this render.
                let title = self.t("ui_textures");
                self.with_textures_state(|app| app.files_page(ui, &title, !generic));
            }
            BrowserKind::Audio => self.audio_page(ui, generic),
            BrowserKind::Materials => self.materials_page(ui, generic),
            BrowserKind::Adb => self.adb_page(ui, generic),
            BrowserKind::Scripts => self.scripts_page(ui, generic),
            BrowserKind::Items | BrowserKind::Storm if !generic => self.items_page(ui),
            BrowserKind::Localization if !generic => self.lang_page(ui),
            _ => {
                let title = format!(
                    "{} — {} ({})",
                    self.t("ui_browser"),
                    self.t(self.browser.kind.title_key()),
                    self.t("ui_browser_generic"),
                );
                self.files_page(ui, &title, false);
            }
        }
    }
}
