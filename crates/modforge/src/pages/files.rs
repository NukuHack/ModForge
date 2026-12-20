//! Files body (Browser Files/Textures kinds and every kind's
//! Generic view): browse/search every file in the game Data
//! paks (or a mod folder), preview it, edit XML structurally,
//! and clone/extract it preserving its inner path. Indexing reads
//! pak central directories only; a file's bytes are read on
//! selection. Nothing loads on page open or selector change —
//! the Load button, Settings Load now, or the startup toggle.

use super::{
    attr_rows, kind_controls, kind_status_line, list_column, load_prompt, loading_placeholder,
    mod_folder, muted_label, muted_small, pick_folder, search_field, truncate_ellipsis,
    vscroll_min, warning_line, App, ConfirmAction, FileDetail, FilePreview, FilesSource, JobMsg,
    PathBuf, PendingFileWrite, ACCENT, MUTED, WARNING,
};
use modforge_core::files::{
    clone_set, collect_file_index, read_indexed, read_indexed_prefix, GenericXml, IndexedFile,
    TypeFilter,
};
use modforge_core::xml::XmlNode;

/// Preview/editor read cap: bigger files show metadata and can
/// still be cloned/extracted (those read the full bytes).
type ClonePayload = Vec<(String, Vec<u8>)>;

const PREVIEW_CAP: u64 = 8 * 1024 * 1024;
const TEXT_PREVIEW_CHARS: usize = 256 * 1024;

fn hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (row, chunk) in bytes.chunks(16).enumerate() {
        use std::fmt::Write as _;
        let _ = write!(out, "{:08x}  ", row * 16);
        for byte in chunk {
            let _ = write!(out, "{byte:02x} ");
        }
        for _ in chunk.len()..16 {
            out.push_str("   ");
        }
        out.push_str(" |");
        for byte in chunk {
            out.push(if byte.is_ascii_graphic() || *byte == b' ' {
                *byte as char
            } else {
                '.'
            });
        }
        out.push_str("|\n");
    }
    out
}

/// Filter index rows by predicate; large bases scan in
/// parallel chunks, order preserved by joining in chunk
/// order. One helper for path search and type filter — the
/// type scan used to be single-threaded over the full ~1M
/// index while path search was parallel over a subset,
/// which is why typing in the type field felt slow.
fn filter_indices(
    base: &[usize],
    entries: &[IndexedFile],
    pred: &(dyn Fn(&IndexedFile) -> bool + Sync),
) -> Vec<usize> {
    if base.len() <= 40_000 {
        return base
            .iter()
            .copied()
            .filter(|&i| pred(&entries[i]))
            .collect();
    }
    let workers = std::thread::available_parallelism()
        .map_or(4, std::num::NonZeroUsize::get)
        .min(8);
    let chunk = base.len().div_ceil(workers);
    std::thread::scope(|scope| {
        // Collect handles first so all chunks spawn before
        // any join (lazy iterator would run them serially).
        #[allow(clippy::needless_collect, reason = "spawn all chunks before joining")]
        let handles: Vec<_> = base
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .copied()
                        .filter(|&i| pred(&entries[i]))
                        .collect::<Vec<usize>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(modforge_core::util::join_worker)
            .collect()
    })
}

impl App {
    /// `title` is the Browser kind/view heading (Files,
    /// Textures, or a Generic kind); `textures` marks the
    /// Browser Textures specific view (DDS preview in the
    /// detail pane).
    pub(super) fn files_page(&mut self, ui: &mut egui::Ui, title: &str, textures: bool) {
        self.kind_header(
            ui,
            title,
            "Browse every file in the paks; preview, edit XML, clone into a mod.",
        );
        kind_controls(ui, |ui| {
            let mods: &[modforge_core::model::ModData] =
                self.forge.as_ref().map_or(&[], |f| f.mods.as_slice());
            let labels = super::ModSelectorLabels {
                mod_label: self.t("ui_mod"),
                base_game: self.t("ui_base_game"),
                not_found: self.t("ui_mods_not_Found"),
            };
            let open = super::kind_toolbar(
                ui,
                mods,
                &labels,
                &mut self.files.source,
                &mut self.files.pending_source,
                &mut self.files.search,
                &super::KindToolbar {
                    selector_id: "files_mod",
                    search_hint: "filter path",
                    search_width: 240.0,
                    search_id: "files_search",
                    file_filter: ("Files", &["pak", "zip"]),
                },
            );
            search_field(
                ui,
                &mut self.files.type_filter,
                "type/ext (xml, dds, Lua…)",
                150.0,
                None,
            );
            if let Some(path) = open {
                let label = path.display().to_string();
                self.load_files_from(path, label);
            }
        });
        let status = (!self.files.source_label.is_empty()).then(|| {
            format!(
                "{} — {} file(s){}",
                self.files.source_label,
                self.files.entries.len(),
                if self.files.dirty() {
                    " · unsaved changes"
                } else {
                    ""
                }
            )
        });
        kind_status_line(ui, status.as_deref().map(|t| (t, MUTED)));

        // Filtered indices cached by (search, type filter).
        // The type subset is cached separately: with the
        // Textures preset ("dds,dds.*") search keystrokes scan
        // only textures, not the full ~1M-file index (that was
        // the slow texture search). Large subsets filter in
        // parallel chunks; typing that extends the previous
        // search rescans only the previous result.
        if self
            .files
            .type_cache
            .as_ref()
            .is_none_or(|(key, _)| *key != self.files.type_filter)
        {
            let filter = TypeFilter::parse(&self.files.type_filter);
            let all: Vec<usize> = (0..self.files.entries.len()).collect();
            let subset: std::sync::Arc<[usize]> = if filter.is_empty() {
                all.into()
            } else {
                filter_indices(&all, &self.files.entries, &|e| filter.matches(e)).into()
            };
            self.files.type_cache = Some((self.files.type_filter.clone(), subset));
            self.files.filter_cache = None;
        }
        if self
            .files
            .filter_cache
            .as_ref()
            .is_none_or(|(key, _)| key.0 != self.files.search || key.1 != self.files.type_filter)
        {
            let filter_key = (self.files.search.clone(), self.files.type_filter.clone());
            let needle = self.files.search.trim().to_owned();
            let reuse: Option<std::sync::Arc<[usize]>> =
                self.files
                    .filter_cache
                    .as_ref()
                    .and_then(|((old_search, old_type), indices)| {
                        (old_type == &self.files.type_filter
                            && !old_search.is_empty()
                            && self.files.search.starts_with(old_search.as_str()))
                        .then(|| std::sync::Arc::clone(indices))
                    });
            // Arc clones: a keystroke over the ~1M index
            // used to memcpy the whole subset Vec.
            let base: std::sync::Arc<[usize]> = match reuse {
                Some(previous) => previous,
                None => self.files.type_cache.as_ref().map_or_else(
                    || std::sync::Arc::from([]),
                    |(_, subset)| std::sync::Arc::clone(subset),
                ),
            };
            let indices: std::sync::Arc<[usize]> = if needle.is_empty() {
                base
            } else {
                filter_indices(&base, &self.files.entries, &|e| e.matches_path(&needle)).into()
            };
            self.files.filter_cache = Some((filter_key, indices));
        }

        let list_height = self.page_list_height(210.0);
        let mut select: Option<usize> = None;
        let mut load_clicked = false;
        ui.horizontal_top(|ui| {
            let (list_width, label_chars) = list_column(ui, 150.0, 16, 80);
            // Leave room for the trailing source/size label so
            // rows never exceed the fixed list width (the
            // scrollbar used to wander with name lengths).
            ui.vertical(|ui| {
                ui.set_width(list_width);
                ui.set_max_width(list_width);
                let entries = &self.files.entries;
                let selected = self.files.selected;
                let indices: &[usize] = self
                    .files
                    .filter_cache
                    .as_ref()
                    .map_or(&[], |(_, indices)| indices);
                if self.files.loaded_source.as_ref() != Some(&self.files.source) {
                    if load_prompt(
                        ui,
                        if textures { "Load textures" } else { "Load files" },
                        "Nothing loads by itself — Load, open a folder/pak, or Load now in Settings.",
                    ) {
                        load_clicked = true;
                    }
                } else if indices.is_empty() {
                    muted_label(ui, "No files match.");
                }
                let row_count = if self.files.loaded_source.as_ref() == Some(&self.files.source) {
                    indices.len()
                } else {
                    0
                };
                vscroll_min("files_list", 320.0, list_height).show_rows(
                    ui,
                    24.0,
                    row_count,
                    |ui, range| {
                        for &idx in &indices[range] {
                            let entry = &entries[idx];
                            ui.horizontal(|ui| {
                                let full = entry.location();
                                if ui
                                    .selectable_label(
                                        selected == Some(idx),
                                        &*truncate_ellipsis(
                                            entry.inner.as_str().into(),
                                            label_chars,
                                            label_chars,
                                        ),
                                    )
                                    .on_hover_text(full)
                                    .clicked()
                                {
                                    select = Some(idx);
                                }
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} · {}",
                                        entry.source,
                                        modforge_core::util::human_bytes(entry.size)
                                    ))
                                    .color(MUTED)
                                    .size(11.0),
                                );
                            });
                        }
                    },
                );
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                if self.files.loaded_source.as_ref() == Some(&self.files.source) {
                    self.file_detail(ui, list_height, textures);
                } else {
                    muted_label(ui, "Select a file to preview it.");
                }
            });
        });
        if load_clicked {
            let source = self.files.source.clone();
            self.load_files_source(&source);
        }
        if let Some(idx) = select {
            self.open_file(idx);
        }
    }

    fn file_detail(&mut self, ui: &mut egui::Ui, height: f32, textures: bool) {
        let Some(selected) = self.files.selected else {
            muted_label(ui, "Select a file to preview it.");
            return;
        };
        let Some(entry) = self.files.entries.get(selected).cloned() else {
            return;
        };
        if !self
            .files
            .detail_entry
            .as_ref()
            .is_some_and(|d| d.same_location(&entry))
            && !self
                .files
                .detail_pending
                .as_deref()
                .is_some_and(|l| entry.location_eq(l))
        {
            // Detail slot holds another kind's Generic file;
            // selecting in this list reloads it (open_file).
            muted_label(ui, "Select a file to preview it.");
            return;
        }
        if self.files.detail.is_none()
            && !self
                .files
                .detail_pending
                .as_deref()
                .is_some_and(|l| entry.location_eq(l))
        {
            // Detail was invalidated by an edit/save elsewhere:
            // re-read so the preview shows the edited version.
            self.spawn_file_detail(entry.clone());
        }
        self.file_detail_entry(ui, height, textures, &entry);
    }

    /// Generic detail for a kind entry (Materials/ADB/Audio/
    /// Scripts): same list on the left, only this right side
    /// changes with the Specific/Generic toggle. Detail loads
    /// on a worker like `open_file`; dirty Generic edits are
    /// never silently replaced by a new selection.
    pub(super) fn generic_detail_ui(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        entry: &IndexedFile,
    ) {
        if !self
            .files
            .detail_entry
            .as_ref()
            .is_some_and(|d| d.same_location(entry))
            && !self
                .files
                .detail_pending
                .as_deref()
                .is_some_and(|l| entry.location_eq(l))
        {
            if self.files.dirty() {
                muted_label(
                    ui,
                    "Unsaved Generic edits for another file — save or discard them first.",
                );
                if ui.button("Discard Generic edits").clicked() {
                    self.files.detail = None;
                    self.files.detail_entry = None;
                }
                return;
            }
            self.spawn_file_detail(entry.clone());
        }
        self.file_detail_entry(ui, height, false, entry);
    }

    fn spawn_file_detail(&mut self, entry: IndexedFile) {
        self.files.drafts.clear();
        self.files.detail = None;
        let location = entry.location();
        self.files.detail_entry = Some(entry.clone());
        self.files.detail_pending = Some(location.clone());
        let textures = self.files_target_textures;
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            let detail = build_file_detail(&entry);
            let _ = tx.send(JobMsg::FileDetailLoaded(
                textures,
                location,
                Box::new(detail),
            ));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    fn file_detail_entry(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        textures: bool,
        entry: &IndexedFile,
    ) {
        ui.label(egui::RichText::new(entry.location()).strong().color(ACCENT));
        muted_small(
            ui,
            format!(
                "{} · {} · {}{}",
                entry.kind(),
                modforge_core::util::human_bytes(entry.size),
                entry.inner,
                if entry.loose.is_some() {
                    " · loose file"
                } else {
                    " · inside a pak"
                }
            ),
        );
        if let Some(detail) = &self.files.detail {
            warning_line(ui, "Novel shapes", &detail.novel);
            if let Some(xml) = &detail.xml {
                warning_line(ui, "Edited save will drop/move", &xml.lossy);
            }
        }

        // Browser Textures kind: decoded DDS preview (split
        // set assembled) above the generic actions, so clone/
        // extract/hex below still work on the raw parts.
        if textures && modforge_core::files::split_dds_base(&entry.inner).is_some() {
            self.texture_preview_ui(ui, &entry);
        }

        // Actions row: save/copy for XML, clone/extract for all.
        let mut action: Option<FileAction> = None;
        ui.horizontal(|ui| {
            let dirty = self.files.dirty();
            let has_xml = self.files.detail.as_ref().is_some_and(|d| d.xml.is_some());
            if ui
                .add_enabled(
                    has_xml && entry.loose.is_some() && dirty,
                    egui::Button::new("Save"),
                )
                .clicked()
            {
                action = Some(FileAction::Save);
            }
            if ui
                .add_enabled(has_xml, egui::Button::new("Save as…"))
                .clicked()
            {
                action = Some(FileAction::SaveAs);
            }
            if ui
                .add_enabled(has_xml, egui::Button::new("Copy XML"))
                .clicked()
            {
                action = Some(FileAction::CopyXml);
            }
            if let Some(kind) = super::browser::specific_kind_for(&entry.inner)
                && (self.browser.kind == crate::app::BrowserKind::Files
                    || self.browser.view == crate::app::BrowserView::Generic)
                && ui
                    .button(format!("Open in {} editor", self.t(kind.title_key())))
                    .clicked()
            {
                action = Some(FileAction::OpenSpecific);
            }
            if ui.button("Copy path").clicked() {
                ui.ctx().copy_text(entry.inner.clone());
                self.success("Inner path copied.".to_owned());
            }
            ui.separator();
            let mut clone_mod = self.files.clone_mod;
            self.mod_selector(ui, "files_clone_mod", &mut clone_mod, false, None);
            self.files.clone_mod = clone_mod;
            if ui
                .add_enabled(clone_mod.is_some(), egui::Button::new("Clone into mod"))
                .on_hover_text(
                    "Copy to <mod>/Data/<inner path> (edited XML clones the edited text)",
                )
                .clicked()
            {
                action = Some(FileAction::Clone);
            }
            if ui.button("Extract to…").clicked() {
                action = Some(FileAction::Extract);
            }
            if has_xml && let Some(detail) = &mut self.files.detail {
                ui.checkbox(&mut detail.show_raw, "Raw XML");
            }
        });

        if self.files.detail.is_none() && self.files.detail_pending.is_some() {
            loading_placeholder(ui, height.min(320.0));
            return;
        }
        // Textures Specific is the preview above; the hex
        // dump is Generic-view only.
        if textures && modforge_core::files::split_dds_base(&entry.inner).is_some() {
            match action {
                Some(FileAction::OpenSpecific) => self.open_specific(&entry),
                Some(FileAction::Clone) => self.clone_file_entry(&entry),
                Some(FileAction::Extract) => self.extract_file_entry(&entry),
                _ => {}
            }
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("file_detail")
            .auto_shrink([false, false])
            .max_height(height)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.file_detail_body(ui, &entry);
            });

        match action {
            Some(FileAction::OpenSpecific) => self.open_specific(&entry),
            Some(FileAction::Save) => self.save_file_xml_entry(&entry),
            Some(FileAction::SaveAs) => self.save_file_xml_as_entry(&entry),
            Some(FileAction::CopyXml) => {
                // Only the detail's own entry: copying another
                // kind's Generic XML under this file's name
                // would misattribute it.
                let detail_is_entry = self
                    .files
                    .detail_entry
                    .as_ref()
                    .is_some_and(|d| d.same_location(&entry));
                if detail_is_entry
                    && let Some(xml) = self.files.detail.as_ref().and_then(|d| d.xml.as_ref())
                {
                    ui.ctx().copy_text(xml.serialize());
                    if xml.lossy.is_empty() {
                        self.success("XML copied.".to_owned());
                    } else {
                        self.success(format!(
                            "XML copied — reserialize dropped/moved: {}",
                            xml.lossy.join(", ")
                        ));
                    }
                }
            }
            Some(FileAction::Clone) => self.clone_file_entry(&entry),
            Some(FileAction::Extract) => self.extract_file_entry(&entry),
            None => {}
        }
    }

    fn file_detail_body(&mut self, ui: &mut egui::Ui, entry: &IndexedFile) {
        let Some(detail) = &mut self.files.detail else {
            return;
        };
        if let Some(xml) = &mut detail.xml
            && !detail.show_raw
        {
            let mut drafts = std::mem::take(&mut self.files.drafts);
            let mut changed = false;
            // Root cannot be removed; children can.
            xml_element_ui(
                ui,
                &mut xml.root,
                &mut "root".to_owned(),
                true,
                &mut drafts,
                &mut changed,
            );
            self.files.drafts = drafts;
            if changed {
                let text = xml.serialize();
                detail.dirty = detail
                    .saved_text
                    .as_ref()
                    .is_some_and(|saved| text != *saved);
                detail.preview = FilePreview::Text {
                    text: truncate_chars(&text, TEXT_PREVIEW_CHARS),
                    truncated: text.chars().count() > TEXT_PREVIEW_CHARS,
                };
            }
            return;
        }
        let mut load_more = false;
        match &detail.preview {
            FilePreview::Text { text, truncated } => {
                if *truncated {
                    ui.label(
                        egui::RichText::new("Preview truncated.")
                            .color(WARNING)
                            .size(12.0),
                    );
                }
                ui.add(
                    egui::Label::new(egui::RichText::new(text.as_str()).monospace().size(12.0))
                        .wrap_mode(egui::TextWrapMode::Extend),
                );
            }
            FilePreview::Hex { text, loaded } => {
                let total = entry.size;
                muted_small(
                    ui,
                    format!(
                        "Binary file — {} of {} shown:",
                        modforge_core::util::human_bytes(*loaded as u64),
                        modforge_core::util::human_bytes(total)
                    ),
                );
                ui.add(
                    egui::Label::new(egui::RichText::new(text.as_str()).monospace().size(12.0))
                        .wrap_mode(egui::TextWrapMode::Extend),
                );
                if (*loaded as u64) < total {
                    if self.files.hex_chunk_kb == 0 {
                        self.files.hex_chunk_kb = 64;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Load next").clicked() {
                            load_more = true;
                        }
                        ui.add(
                            egui::DragValue::new(&mut self.files.hex_chunk_kb)
                                .range(1..=65536)
                                .suffix(" KB"),
                        );
                    });
                }
            }
            FilePreview::Note(text) => muted_label(ui, text.clone()),
        }
        if load_more {
            self.load_more_hex(entry);
        }
    }

    /// DDS preview block for the Browser Textures kind:
    /// decoded image (split set assembled), dimensions, and
    /// convert-to-PNG. Decode happens once per selected
    /// location and is cached (failures included); selecting
    /// is the deliberate trigger, like the hex/text preview.
    fn texture_preview_ui(&mut self, ui: &mut egui::Ui, entry: &IndexedFile) {
        self.ensure_texture_preview(entry);
        let mut save_png = false;
        if self
            .browser
            .texture_pending
            .as_deref()
            .is_some_and(|l| entry.location_eq(l))
        {
            loading_placeholder(ui, 220.0);
            return;
        }
        if let Some(preview) = &self.browser.texture_preview
            && entry.location_eq(&preview.location)
        {
            if let Some(handle) = &preview.handle {
                let scale = (ui.available_width() / preview.width.max(1) as f32)
                    .min(420.0 / preview.height.max(1) as f32)
                    .min(4.0);
                ui.image((
                    handle.id(),
                    egui::vec2(preview.width as f32 * scale, preview.height as f32 * scale),
                ));
            }
            muted_small(ui, preview.note.clone());
            if preview.handle.is_some() && ui.button("Save as PNG…").clicked() {
                save_png = true;
            }
        }
        if save_png {
            self.save_texture_png(entry);
        }
    }

    fn ensure_texture_preview(&mut self, entry: &IndexedFile) {
        if self
            .browser
            .texture_preview
            .as_ref()
            .is_some_and(|p| entry.location_eq(&p.location))
            || self
                .browser
                .texture_pending
                .as_deref()
                .is_some_and(|l| entry.location_eq(l))
        {
            return;
        }
        let location = entry.location();
        self.browser.texture_pending = Some(location.clone());
        let set = clone_set(&self.files.entries, entry);
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            let result = decode_texture_set(set);
            let _ = tx.send(JobMsg::TexturePreviewLoaded(location, result));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    /// Convert the selected texture to a PNG file (decoded
    /// fresh; the preview cache keeps only the GPU texture).
    fn save_texture_png(&self, entry: &IndexedFile) {
        let stem = entry
            .inner
            .rsplit('/')
            .next()
            .unwrap_or("texture")
            .split(".dds")
            .next()
            .unwrap_or("texture");
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("{stem}.png"))
            .add_filter("PNG", &["png"])
            .save_file()
        else {
            return;
        };
        // Decode + encode + write on a worker: a 4K texture
        // must not freeze the click frame.
        let set = clone_set(&self.files.entries, entry);
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            use image::ImageEncoder as _;
            let result = (|| -> Result<String, String> {
                let (rgba, _) = decode_texture_set(set)?;
                let mut buf = Vec::new();
                image::codecs::png::PngEncoder::new(&mut buf)
                    .write_image(
                        &rgba.pixels,
                        rgba.width,
                        rgba.height,
                        image::ExtendedColorType::Rgba8,
                    )
                    .map_err(|e| format!("Cannot encode PNG: {e}"))?;
                std::fs::write(&path, buf)
                    .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
                Ok(format!("Saved {}", path.display()))
            })();
            let _ = tx.send(JobMsg::FileWritten(result));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    /// Load the file index for the selector source.
    pub fn load_files_source(&mut self, source: &FilesSource) {
        self.files.pending_source = Some(source.clone());
        if let Some((path, label)) = self.resolve_load_source(source) {
            self.load_files_from(path, label);
        }
    }

    pub fn load_files_from(&mut self, path: PathBuf, label: String) {
        let dirty = self.files.dirty();
        super::take_pending_source(
            &mut self.files.pending_source,
            &mut self.files.source,
            dirty,
            self.discard_confirmed,
        );
        if self.files.dirty() && !self.discard_confirmed {
            self.confirm_discard(crate::app::PendingDiscard::LoadFiles(
                path,
                label,
                self.files_target_textures,
            ));
            return;
        }
        // loaded_source is set when the result lands (payload
        // carries the source): marking it here stranded the
        // page loaded-but-empty when spawn was busy-refused.
        let source = self.files.source.clone();
        let textures = self.files_target_textures;
        // Fingerprint of the confirmed-discarded dirty state:
        // dirty flags stay set until the load lands and
        // matches, so a refused/failed spawn loses nothing.
        let discard_fingerprint = if self.discard_confirmed {
            self.files.dirty_fingerprint()
        } else {
            None
        };
        crate::jobs::spawn_gated!(self, self.files.load_gate, source, |token, tx| {
            let (entries, skipped) = collect_file_index(&path);
            let _ = tx.send(JobMsg::FilesLoaded(
                textures,
                token,
                label,
                entries,
                skipped,
                discard_fingerprint,
            ));
        });
    }

    /// Select a file: preview/detail parses on a plain worker
    /// thread (placeholder + spinner meanwhile, stale results
    /// dropped), never on the click frame. Dirty XML asks
    /// before being discarded.
    pub fn open_file(&mut self, index: usize) {
        // No same-target exemption: re-opening the selected
        // file discards its Generic edits just like switching.
        if self.files.dirty() && !self.discard_confirmed {
            let (source, inner) = self
                .files
                .entries
                .get(index)
                .map(|entry| (entry.source.to_string(), entry.inner.clone()))
                .unwrap_or_default();
            self.confirm_discard(crate::app::PendingDiscard::OpenFile(
                index,
                self.files_target_textures,
                source,
                inner,
            ));
            return;
        }
        let Some(entry) = self.files.entries.get(index).cloned() else {
            return;
        };
        self.files.selected = Some(index);
        self.spawn_file_detail(entry);
    }

    /// Page more binary bytes into the hex preview (chunk size
    /// from the shared KB input, kept across clicks/files).
    fn load_more_hex(&mut self, entry: &IndexedFile) {
        let entry = entry.clone();
        let loaded = match self.files.detail.as_ref().map(|d| &d.preview) {
            Some(FilePreview::Hex { loaded, .. }) => *loaded,
            _ => return,
        };
        let chunk = self.files.hex_chunk_kb.max(1) * 1024;
        let target = (loaded + chunk) as u64;
        match read_indexed_prefix(&entry, target) {
            Ok(bytes) => {
                if let Some(detail) = &mut self.files.detail {
                    detail.preview = FilePreview::Hex {
                        loaded: bytes.len(),
                        text: hex_dump(&bytes),
                    };
                }
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    /// Ctrl+S / Save: write edited XML back to its loose file.
    pub fn save_file_xml(&mut self) {
        // The detail's own entry, not the Files selection:
        // in a kind's Generic view the detail is that kind's
        // file while `selected` still points at the Files
        // list — saving through it overwrote a different file.
        let Some(entry) = self.files.detail_entry.clone() else {
            return;
        };
        self.save_file_xml_entry(&entry);
    }

    fn save_file_xml_entry(&mut self, entry: &IndexedFile) {
        // Never write the detail text into a different file
        // than the one it was loaded from.
        if !self
            .files
            .detail_entry
            .as_ref()
            .is_some_and(|d| d.same_location(entry))
        {
            return;
        }
        let entry = entry.clone();
        let Some(path) = entry.loose else {
            self.warn("This file is inside a pak — use Save as… or Clone into mod.".to_owned());
            return;
        };
        let Some(detail) = &mut self.files.detail else {
            return;
        };
        if !detail.dirty {
            return;
        }
        let Some(text) = detail.xml.as_ref().map(GenericXml::serialize) else {
            return;
        };
        match modforge_core::util::write_xml(&text, &path) {
            Ok(()) => {
                detail.saved_text = Some(text);
                detail.dirty = false;
                let lossy = detail
                    .xml
                    .as_mut()
                    .map(|xml| std::mem::take(&mut xml.lossy))
                    .unwrap_or_default();
                self.success(super::EntrySave::saved_message(&path, &lossy));
            }
            Err(e) => self.error(format!("Cannot save {}: {e}", path.display())),
        }
    }

    fn save_file_xml_as_entry(&mut self, entry: &IndexedFile) {
        // Same guard as Save: the detail text belongs to
        // detail_entry, never to a different pane entry.
        if !self
            .files
            .detail_entry
            .as_ref()
            .is_some_and(|d| d.same_location(entry))
        {
            return;
        }
        let entry = entry.clone();
        let file_name = entry
            .inner
            .rsplit('/')
            .next()
            .unwrap_or("file.xml")
            .to_owned();
        let Some(path) = rfd::FileDialog::new().set_file_name(&file_name).save_file() else {
            return;
        };
        let Some(detail) = &mut self.files.detail else {
            return;
        };
        let Some(text) = detail.xml.as_ref().map(GenericXml::serialize) else {
            return;
        };
        // Unedited: raw bytes verbatim, no reserialize (a
        // reserialize drops comments/layout silently).
        let written = if detail.dirty {
            modforge_core::util::write_xml(&text, &path)
        } else {
            match read_indexed(&entry) {
                Ok(bytes) => modforge_core::util::write_atomic(&path, &bytes),
                Err(e) => Err(e),
            }
        };
        match written {
            Ok(()) => {
                let was_dirty = detail.dirty;
                detail.saved_text = Some(text);
                detail.dirty = false;
                // Clean save-as wrote raw bytes (shapes kept,
                // warning stays); dirty reserialized.
                let lossy = if was_dirty {
                    detail
                        .xml
                        .as_mut()
                        .map(|xml| std::mem::take(&mut xml.lossy))
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                self.success(super::EntrySave::saved_message(&path, &lossy));
            }
            Err(e) => self.error(format!("Cannot save {}: {e}", path.display())),
        }
    }

    /// Bytes a clone/extract writes: edited XML when the
    /// dirty detail belongs to this entry, else the file's
    /// raw bytes. The Generic detail is shared across kinds,
    /// so a dirty detail for file A must never clone/extract
    /// into file B's inner path (it did: no location check).
    pub(crate) fn entry_bytes(&mut self, entry: &IndexedFile) -> Option<(IndexedFile, Vec<u8>)> {
        let entry = entry.clone();
        let detail_is_entry = self
            .files
            .detail_entry
            .as_ref()
            .is_some_and(|d| d.same_location(&entry));
        if let Some(detail) = &self.files.detail
            && detail.dirty
            && let Some(xml) = &detail.xml
        {
            if detail_is_entry {
                let lossy = xml.lossy.clone();
                let bytes = xml.serialize().into_bytes();
                if !lossy.is_empty() {
                    self.warn(format!(
                        "Edited XML clone/extract reserializes — dropped/moved: {}",
                        lossy.join(", ")
                    ));
                }
                return Some((entry, bytes));
            }
            let other = self
                .files
                .detail_entry
                .as_ref()
                .map_or("<unknown>", |d| d.inner.as_str())
                .to_owned();
            self.warn(format!(
                "Unsaved XML edits for {other} were not included — cloning {} as-is",
                entry.inner
            ));
        }
        match read_indexed(&entry) {
            Ok(bytes) => Some((entry, bytes)),
            Err(e) => {
                self.error(e.to_string());
                None
            }
        }
    }

    /// Clone/extract payload: the selected file (edited XML
    /// when dirty) plus, for a split DDS, the whole set.
    fn entry_set_bytes(&mut self, entry: &IndexedFile) -> Option<(IndexedFile, ClonePayload)> {
        let (entry, bytes) = self.entry_bytes(entry)?;
        let mut bytes = Some(bytes);
        let set = clone_set(&self.files.entries, &entry);
        let mut files = Vec::with_capacity(set.len());
        for member in set {
            if member.inner == entry.inner {
                files.push((member.inner, bytes.take().unwrap_or_default()));
            } else {
                match read_indexed(&member) {
                    Ok(member_bytes) => files.push((member.inner, member_bytes)),
                    Err(e) => {
                        self.error(e.to_string());
                        return None;
                    }
                }
            }
        }
        Some((entry, files))
    }

    fn clone_file_entry(&mut self, entry: &IndexedFile) {
        let Some(mod_index) = self.files.clone_mod else {
            return;
        };
        let Some((entry, files)) = self.entry_set_bytes(entry) else {
            return;
        };
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let Some(m) = forge.mods.get(mod_index) else {
            return;
        };
        let base = modforge_core::paths::existing_child_ci(
            &mod_folder(&forge.user_config.game_dir, &m.id),
            "Data",
        );
        let done = if files.len() > 1 {
            format!(
                "Cloned {} (split-DDS set, {} files) into mod {}",
                entry.inner,
                files.len(),
                m.id
            )
        } else {
            format!("Cloned {} into mod {}", entry.inner, m.id)
        };
        self.write_preserving_confirmed(base, files, done);
    }

    fn extract_file_entry(&mut self, entry: &IndexedFile) {
        let Some((entry, files)) = self.entry_set_bytes(entry) else {
            return;
        };
        let Some(dir) = pick_folder() else {
            return;
        };
        let done = format!("Extracted {} to {}", entry.inner, dir.display());
        self.write_preserving_confirmed(dir, files, done);
    }

    fn write_preserving_confirmed(
        &mut self,
        base: PathBuf,
        files: ClonePayload,
        done_message: String,
    ) {
        let pending = PendingFileWrite {
            base,
            files,
            done_message,
        };
        if let Some(target) = pending.existing_target() {
            let count = pending.files.len();
            self.files.pending_write = Some(pending);
            self.confirm(
                "Overwrite existing file?".to_owned(),
                if count > 1 {
                    format!(
                        "{} already exists. Overwrite the whole set ({count} files)?",
                        target.display()
                    )
                } else {
                    format!("{} already exists. Overwrite it?", target.display())
                },
                ConfirmAction::OverwriteFile,
            );
            return;
        }
        match pending.write_all(false) {
            Ok(()) => self.success(pending.done_message),
            Err(e) => self.error(e.to_string()),
        }
    }

    pub fn run_pending_file_write(&mut self) {
        let mut pending = self.files.pending_write.take();
        self.finish_pending_write(&mut pending);
    }
}

/// Read + parse one file's preview/detail. Runs on a worker
/// thread (see `open_file`); pure given the indexed entry.
fn build_file_detail(entry: &IndexedFile) -> FileDetail {
    let note = |preview| FileDetail {
        preview,
        xml: None,
        novel: Vec::new(),
        saved_text: None,
        dirty: false,
        show_raw: false,
    };
    if entry.size > PREVIEW_CAP {
        // Binary files still page in as hex; text/XML over
        // the cap stays a note (clone/extract work either way).
        let preview = match read_indexed_prefix(entry, 512) {
            Ok(bytes)
                if modforge_core::xml::decode_bytes(&bytes).is_none_or(|t| t.contains('\0')) =>
            {
                FilePreview::Hex {
                    loaded: bytes.len(),
                    text: hex_dump(&bytes),
                }
            }
            _ => FilePreview::Note(format!(
                "Too large to preview ({}); clone/extract still work.",
                modforge_core::util::human_bytes(entry.size)
            )),
        };
        return note(preview);
    }
    match read_indexed(entry) {
        Ok(bytes) => {
            let xml = if entry.is_xml_like() {
                GenericXml::parse(&bytes)
            } else {
                None
            };
            let (preview, saved_text, novel) = if let Some(doc) = &xml {
                let text = doc.serialize();
                (
                    FilePreview::Text {
                        truncated: text.chars().count() > TEXT_PREVIEW_CHARS,
                        text: truncate_chars(&text, TEXT_PREVIEW_CHARS),
                    },
                    Some(text),
                    doc.novel_shapes(),
                )
            } else if let Some(text) =
                modforge_core::xml::decode_bytes(&bytes).filter(|t| !t.contains('\0'))
            {
                (
                    FilePreview::Text {
                        truncated: text.chars().count() > TEXT_PREVIEW_CHARS,
                        text: truncate_chars(&text, TEXT_PREVIEW_CHARS),
                    },
                    None,
                    Vec::new(),
                )
            } else {
                (
                    FilePreview::Hex {
                        loaded: bytes.len().min(512),
                        text: hex_dump(&bytes[..bytes.len().min(512)]),
                    },
                    None,
                    Vec::new(),
                )
            };
            FileDetail {
                preview,
                xml,
                novel,
                saved_text,
                dirty: false,
                show_raw: false,
            }
        }
        Err(e) => note(FilePreview::Note(format!("Cannot read: {e}"))),
    }
}

/// Decode the selected texture, assembling its split-DDS
/// set from the indexed parts (pak or loose). The colour
/// main wins; an alpha-only set previews the alpha
/// companion. Returns the image plus a dimensions/parts
/// note, or the reason no preview is possible.
fn decode_texture_set(
    set: Vec<IndexedFile>,
) -> Result<(modforge_core::tex::codec::Rgba, String), String> {
    let mut color_main = None;
    let mut alpha_main = None;
    let mut color_chunks: Vec<(u32, IndexedFile)> = Vec::new();
    let mut alpha_chunks: Vec<(u32, IndexedFile)> = Vec::new();
    for member in set {
        let lower = member.inner.to_lowercase();
        let Some(pos) = lower.rfind(".dds") else {
            continue;
        };
        match &lower[pos + 4..] {
            "" => color_main = Some(member),
            ".a" => alpha_main = Some(member),
            suffix => {
                let Some(part) = suffix.strip_prefix('.') else {
                    continue;
                };
                if let Some(digits) = part.strip_suffix('a') {
                    if let Ok(n) = digits.parse() {
                        alpha_chunks.push((n, member));
                    }
                } else if let Ok(n) = part.parse() {
                    color_chunks.push((n, member));
                }
            }
        }
    }
    let alpha_present = alpha_main.is_some() || !alpha_chunks.is_empty();
    let (main, mut chunks, trimmed_magic, alpha_only) = match color_main {
        Some(main) => (main, color_chunks, false, false),
        None => match alpha_main {
            Some(main) => (main, alpha_chunks, true, true),
            None => {
                return Err(
                    "Preview unavailable: no main .dds (or .dds.a) in this split set.".to_owned(),
                );
            }
        },
    };
    // Largest mip first (.N .. .1), as assembly expects.
    chunks.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    let total: u64 = main.size + chunks.iter().map(|(_, c)| c.size).sum::<u64>();
    if total > 512 * 1024 * 1024 {
        return Err(format!(
            "Preview unavailable: texture set is {} (clone/extract still work).",
            modforge_core::util::human_bytes(total)
        ));
    }
    let part_count = 1 + chunks.len();
    let main_bytes = read_indexed(&main).map_err(|e| format!("Preview unavailable: {e}"))?;
    let mut chunk_bytes = Vec::with_capacity(chunks.len());
    for (_, chunk) in &chunks {
        chunk_bytes.push(read_indexed(chunk).map_err(|e| format!("Preview unavailable: {e}"))?);
    }
    let dds = modforge_core::tex::kcd::assemble_parts(main_bytes, trimmed_magic, &chunk_bytes)
        .map_err(|e| format!("Preview unavailable: {e}"))?;
    let rgba = modforge_core::tex::codec::decode_dds_obj(&dds)
        .map_err(|e| format!("Preview unavailable: {e}"))?;
    let mut note = format!(
        "{}×{} · {}",
        rgba.width,
        rgba.height,
        if part_count > 1 {
            format!("split set assembled from {part_count} part(s)")
        } else {
            "single DDS".to_owned()
        }
    );
    if alpha_only {
        note.push_str(" · alpha companion (no colour main in set)");
    } else if alpha_present {
        note.push_str(" · alpha companion present (not shown; clone/extract carry the whole set)");
    }
    Ok((rgba, note))
}

enum FileAction {
    OpenSpecific,
    Save,
    SaveAs,
    CopyXml,
    Clone,
    Extract,
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.char_indices()
        .nth(max)
        .map_or_else(|| text.to_owned(), |(i, _)| text[..i].to_owned())
}

/// Recursive structured XML editor. Returns true when this
/// element should be removed by its parent. Children render
/// inside collapsing headers (closed by default below the
/// root), so huge trees only build what's expanded.
fn xml_element_ui(
    ui: &mut egui::Ui,
    node: &mut XmlNode,
    // Reused path buffer (push child index, recurse, truncate):
    // a format! per node per frame was thousands of allocs on
    // big table XML.
    path: &mut String,
    is_root: bool,
    drafts: &mut std::collections::HashMap<String, (String, String)>,
    changed: &mut bool,
) -> bool {
    let mut remove_self = false;
    let header = if node.children.is_empty() {
        node.summary()
    } else {
        format!("{} ({} children)", node.tag, node.children.len())
    };
    egui::CollapsingHeader::new(header)
        .id_salt(path.as_str())
        .default_open(is_root)
        .show(ui, |ui| {
            // Attributes, Materials-style rows.
            let row_width = ui.available_width();
            *changed |= attr_rows(ui, &mut node.attrs);
            // Text content (leaf text, or mixed text kept as-is).
            if !node.text.trim().is_empty() || node.children.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_sized([240.0, 20.0], egui::Label::new("text"));
                    let field_width = (row_width - 240.0 - ui.spacing().item_spacing.x).max(80.0);
                    if ui
                        .add(
                            egui::TextEdit::multiline(&mut node.text)
                                .desired_width(field_width)
                                .desired_rows(2),
                        )
                        .changed()
                    {
                        *changed = true;
                    }
                });
            }
            // Add attribute / child element / remove element.
            // No alloc on the hot path: the draft almost
            // always exists after the first frame.
            if !drafts.contains_key(path.as_str()) {
                drafts.insert(path.clone(), (String::new(), String::new()));
            }
            let draft = drafts.get_mut(path.as_str()).expect("draft inserted");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut draft.0)
                        .hint_text("new attribute")
                        .desired_width(180.0),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut draft.1)
                        .hint_text("value")
                        .desired_width(180.0),
                );
                if ui.button("Add attribute").clicked()
                    && modforge_core::util::is_xml_name(draft.0.trim())
                {
                    let name = draft.0.trim().to_owned();
                    let value = std::mem::take(&mut draft.1);
                    node.set_attr(&name, value);
                    draft.0.clear();
                    *changed = true;
                }
                if ui.button("Add element").clicked()
                    && modforge_core::util::is_xml_name(draft.0.trim())
                {
                    node.children.push(XmlNode::new(draft.0.trim().to_owned()));
                    draft.0.clear();
                    *changed = true;
                }
                if !is_root && ui.button("Remove element").clicked() {
                    remove_self = true;
                    *changed = true;
                }
            });
            let mut remove_child: Option<usize> = None;
            let base = path.len();
            for (i, child) in node.children.iter_mut().enumerate() {
                path.truncate(base);
                use std::fmt::Write as _;
                let _ = write!(path, "/{i}");
                if xml_element_ui(ui, child, path, false, drafts, changed) {
                    remove_child = Some(i);
                }
            }
            path.truncate(base);
            if let Some(i) = remove_child {
                node.children.remove(i);
            }
        });
    remove_self
}
