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
    muted_small, page_header, App, BrowserKind, BrowserView, ACCENT, SURFACE, TEXT, TITLEBAR,
};

impl App {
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
        // Say when a filter preset is in force, so an empty
        // list reads as "filtered", not "nothing loaded".
        let preset_note = match (self.browser.kind, self.browser.view) {
            (_, BrowserView::Generic) => {
                let filter = self.browser.kind.generic_type_filter();
                (!filter.is_empty()).then(|| {
                    format!(
                        "Generic view: file list preset to type filter \"{filter}\" (edit or clear it in the type field)."
                    )
                })
            }
            (BrowserKind::Textures, BrowserView::Specific) => Some(
                "Textures: file list preset to type filter \"dds,dds.*\" (main .dds plus split parts)."
                    .to_owned(),
            ),
            (BrowserKind::Storm, BrowserView::Specific) => Some(
                "Storm: item list preset to the Storm type; opening a row reaches the STORM editor."
                    .to_owned(),
            ),
            _ => None,
        };
        if let Some(note) = preset_note {
            muted_small(ui, note);
        }
        ui.add_space(4.0);

        match self.browser.view {
            BrowserView::Generic => {
                let title = format!(
                    "{} — {} ({})",
                    self.t("ui_browser"),
                    self.t(self.browser.kind.title_key()),
                    self.t("ui_browser_generic"),
                );
                self.files_page(ui, &title, false);
            }
            BrowserView::Specific => match self.browser.kind {
                BrowserKind::Files => {
                    let title = self.t("ui_files");
                    self.files_page(ui, &title, false);
                }
                BrowserKind::Textures => {
                    let title = self.t("ui_textures");
                    self.files_page(ui, &title, true);
                }
                BrowserKind::Items | BrowserKind::Storm => self.items_page(ui),
                BrowserKind::Localization => self.lang_page(ui),
                BrowserKind::Audio => self.audio_page(ui),
                BrowserKind::Materials => self.materials_page(ui),
                BrowserKind::Adb => self.adb_page(ui),
                BrowserKind::Scripts => self.scripts_page(ui),
            },
        }
    }
}
