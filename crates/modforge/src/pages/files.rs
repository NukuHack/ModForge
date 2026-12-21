//! Files body (Browser Files/Textures kinds and every kind's
//! Generic view): browse/search every file in the game Data
//! paks (or a mod folder), preview it, edit XML structurally,
//! and clone/extract it preserving its inner path. Indexing reads
//! pak central directories only; a file's bytes are read on
//! selection. Nothing loads on page open or selector change —
//! the Load button, Settings Load now, or the startup toggle.

use super::{
    attr_rows, kind_controls, kind_status_line, list_column, list_column_ui, list_selectable,
    load_prompt, loading_placeholder, loading_prompt, mod_folder, muted_label, muted_small,
    pick_folder, search_field, vscroll_min, warning_line, App, BrowserKind, ConfirmAction,
    FileDetail, FilePreview, FilesTarget, JobMsg, ListSlot, PageSource, PathBuf, PendingFileWrite,
    ACCENT, LOAD_NOTE, MUTED, WARNING,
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
    /// Files list/detail body (Files kind, Textures kind via
    /// its swapped-in state, and row kinds' Generic view);
    /// `textures` marks the Textures specific view (DDS
    /// preview in the detail pane). The Browser scaffold
    /// owns the heading above this body.
    pub(super) fn files_page(
        &mut self,
        ui: &mut egui::Ui,
        target: FilesTarget,
        kind: BrowserKind,
        slot: ListSlot,
        textures: bool,
    ) {
        kind_controls(ui, |ui| {
            let mods: &[modforge_core::model::ModData] =
                self.forge.as_ref().map_or(&[], |f| f.mods.as_slice());
            let labels = super::ModSelectorLabels {
                mod_label: self.t("ui_mod"),
                base_game: self.t("ui_base_game"),
                not_found: self.t("ui_mods_not_Found"),
            };
            let list = match slot {
                ListSlot::List => &mut self.browser.kinds[kind].list,
                ListSlot::Generic => &mut self.browser.kinds[kind].generic,
            };
            let open = super::kind_toolbar(
                ui,
                mods,
                &labels,
                &mut list.pointed,
                &mut list.pending_source,
                &mut list.search,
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
                &mut list.type_filter,
                "type/ext (xml, dds, Lua…)",
                150.0,
                None,
            );
            if let Some(path) = open {
                let label = path.display().to_string();
                self.load_files_from(target, kind, slot, path, label);
            }
        });
        let status = (!self.files_state(target).source_label.is_empty()).then(|| {
            format!(
                "{} — {} file(s){}",
                self.files_state(target).source_label,
                self.files_state(target).entries.len(),
                if self.files_state(target).dirty() {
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
        // only textures, not the full ~1M-file index. Large
        // subsets filter in parallel chunks; typing that
        // extends the previous search rescans only the
        // previous result. Caches live on the index state,
        // keyed by this list's search/type text.
        let search = self.list_state(kind, slot).search.clone();
        let type_filter = self.list_state(kind, slot).type_filter.clone();
        {
            let state = self.files_state_mut(target);
            if state
                .type_cache
                .as_ref()
                .is_none_or(|(key, _)| *key != type_filter)
            {
                let filter = TypeFilter::parse(&type_filter);
                let all: Vec<usize> = (0..state.entries.len()).collect();
                let subset: std::sync::Arc<[usize]> = if filter.is_empty() {
                    all.into()
                } else {
                    filter_indices(&all, &state.entries, &|e| filter.matches(e)).into()
                };
                state.type_cache = Some((type_filter.clone(), subset));
                state.filter_cache = None;
            }
            if state
                .filter_cache
                .as_ref()
                .is_none_or(|(key, _)| key.0 != search || key.1 != type_filter)
            {
                let filter_key = (search.clone(), type_filter.clone());
                let needle = search.trim().to_owned();
                let reuse: Option<std::sync::Arc<[usize]>> =
                    state
                        .filter_cache
                        .as_ref()
                        .and_then(|((old_search, old_type), indices)| {
                            (old_type == &type_filter
                                && !old_search.is_empty()
                                && search.starts_with(old_search.as_str()))
                            .then(|| std::sync::Arc::clone(indices))
                        });
                let base: std::sync::Arc<[usize]> = match reuse {
                    Some(previous) => previous,
                    None => state.type_cache.as_ref().map_or_else(
                        || std::sync::Arc::from([]),
                        |(_, subset)| std::sync::Arc::clone(subset),
                    ),
                };
                let indices: std::sync::Arc<[usize]> = if needle.is_empty() {
                    base
                } else {
                    filter_indices(&base, &state.entries, &|e| e.matches_path(&needle)).into()
                };
                state.filter_cache = Some((filter_key, indices));
            }
        }

        let list_height = self.browser_list_height();
        let pointed = self.list_state(kind, slot).pointed.clone();
        let loaded = self.index_load_state(target, &pointed).is_loaded();
        let loading = self.files_state(target).load_gate.is_loading() || self.busy.is_some();
        let loading_label = self.t("ui_loading");
        let mut select: Option<usize> = None;
        let mut load_clicked = false;
        ui.horizontal_top(|ui| {
            let (list_width, _) = list_column(ui, 150.0, 16, 80);
            list_column_ui(ui, list_width, |ui| {
                let state = match target {
                    FilesTarget::Shared => &self.files,
                    FilesTarget::Textures => &self.textures,
                };
                let entries = &state.entries;
                let selected = self.selected_index(kind, slot);
                let indices: &[usize] = state
                    .filter_cache
                    .as_ref()
                    .map_or(&[], |(_, indices)| indices);
                if !loaded {
                    if loading {
                        loading_prompt(ui, &loading_label, LOAD_NOTE);
                    } else if load_prompt(
                        ui,
                        if textures {
                            "Load textures"
                        } else {
                            "Load files"
                        },
                        LOAD_NOTE,
                    ) {
                        load_clicked = true;
                    }
                } else if indices.is_empty() {
                    muted_label(ui, "No files match.");
                }
                let row_count = if loaded { indices.len() } else { 0 };
                vscroll_min("files_list", 320.0, list_height).show_rows(
                    ui,
                    24.0,
                    row_count,
                    |ui, range| {
                        for &idx in &indices[range] {
                            let entry = &entries[idx];
                            ui.horizontal(|ui| {
                                let full = entry.location();
                                if list_selectable(
                                    ui,
                                    selected == Some(idx),
                                    &entry.inner,
                                    list_width - 150.0,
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
                if loaded {
                    self.file_detail(ui, list_height, target, kind, slot, textures);
                } else {
                    muted_label(ui, "Select a file to preview it.");
                }
            });
        });
        if load_clicked {
            self.load_files_source(target, kind, slot, &pointed);
        }
        if let Some(idx) = select {
            self.open_file(target, kind, slot, idx);
        }
    }

    fn file_detail(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        target: FilesTarget,
        kind: BrowserKind,
        slot: ListSlot,
        textures: bool,
    ) {
        let Some(selected) = self.selected_index(kind, slot) else {
            muted_label(ui, "Select a file to preview it.");
            return;
        };
        let Some(entry) = self.files_state(target).entries.get(selected).cloned() else {
            return;
        };
        if !self
            .files_state(target)
            .detail_entry
            .as_ref()
            .is_some_and(|d| d.same_location(&entry))
            && !self
                .files_state(target)
                .detail_pending
                .as_deref()
                .is_some_and(|l| entry.location_eq(l))
        {
            // Detail slot holds another kind's raw file;
            // selecting in this list reloads it (open_file).
            muted_label(ui, "Select a file to preview it.");
            return;
        }
        // Detail was invalidated by an edit/save elsewhere:
        // re-read so the preview shows the edited version.
        // (A dirty detail is never invalidated, so this
        // cannot discard edits.)
        let _ = self.ensure_file_detail(target, &entry, false);
        self.file_detail_entry(ui, height, target, textures, &entry);
    }

    /// Generic detail for a kind entry (the old Generic
    /// view, kept until the toggle is deleted): header,
    /// actions and raw body for the selected file.
    pub(super) fn generic_detail_ui(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        entry: &IndexedFile,
    ) {
        self.file_detail_entry(ui, height, FilesTarget::Shared, false, entry);
    }

    /// Raw-file section for a kind detail: file actions,
    /// then a collapsible raw body (XML tree / text / hex)
    /// remembered per kind and collapsed by default.
    /// Expanding is the deliberate trigger that loads the
    /// detail on a worker (placeholder meanwhile); a
    /// collapsed section loads nothing. Dirty raw edits
    /// are never silently replaced by a new selection.
    /// `typed_dirty` is the kind editor's unsaved state
    /// for this same file: clone/extract would copy the
    /// saved file, not those edits, so they disable with
    /// the reason instead of copying stale content.
    pub(super) fn raw_section_ui(
        &mut self,
        ui: &mut egui::Ui,
        section: RawSection,
        entry: &IndexedFile,
    ) {
        let RawSection {
            kind,
            height,
            hex_only,
            actions,
            typed_dirty,
        } = section;
        if actions != RawActions::None {
            let action = self.file_actions_ui(ui, FilesTarget::Shared, entry, actions, typed_dirty);
            self.handle_file_action(ui, FilesTarget::Shared, entry, action.as_ref());
        }
        let expanded = self.raw_header_ui(ui, kind, self.raw_dirty_for(entry));
        if typed_dirty {
            ui.label(
                egui::RichText::new(
                    "Unsaved typed edits above — the raw section shows the saved file; \
                     save the typed edits first.",
                )
                .color(WARNING)
                .size(12.0),
            );
        }
        if self.raw_dirty_for(entry) {
            ui.label(
                egui::RichText::new(
                    "Unsaved raw edits — the typed section above still shows the saved \
                     version; save the raw edits first.",
                )
                .color(WARNING)
                .size(12.0),
            );
        }
        if !expanded {
            return;
        }
        if self.ensure_file_detail(FilesTarget::Shared, entry, hex_only) {
            self.raw_body_ui(ui, height, FilesTarget::Shared, entry, None);
        } else {
            muted_label(
                ui,
                "Unsaved raw edits for another file — save or discard them first.",
            );
            if ui.button("Discard raw edits").clicked() {
                self.files.detail = None;
                self.files.detail_entry = None;
            }
        }
    }

    /// Raw section for a row kind (Items/Storm/
    /// Localization): the row's containing file, read-only
    /// with a note until the row-anchor work lands. No
    /// jump to a Files list — the row list, search and
    /// selection stay exactly where they were.
    pub(super) fn row_raw_section_ui(
        &mut self,
        ui: &mut egui::Ui,
        kind: BrowserKind,
        containing: &str,
        note: &str,
    ) {
        if self.raw_header_ui(ui, kind, false) {
            muted_small(ui, format!("Containing file: {containing}"));
            muted_small(ui, note.to_owned());
        }
    }

    /// Collapsible "Raw file" header, expansion remembered
    /// per kind (`KindState::raw_expanded`, collapsed by
    /// default). Returns whether the body should render.
    fn raw_header_ui(&mut self, ui: &mut egui::Ui, kind: BrowserKind, dirty: bool) -> bool {
        ui.add_space(6.0);
        let expanded = self.browser.kinds[kind].raw_expanded;
        let label = self.t("ui_browser_raw_file");
        ui.horizontal(|ui| {
            if ui
                .button(if expanded { "-" } else { "+" })
                .on_hover_text(if expanded {
                    "Collapse raw file"
                } else {
                    "Expand raw file"
                })
                .clicked()
            {
                self.browser.kinds[kind].raw_expanded = !expanded;
            }
            ui.label(egui::RichText::new(label).strong().color(ACCENT));
            if dirty {
                ui.label(egui::RichText::new("●").color(WARNING).size(11.0))
                    .on_hover_text("Unsaved raw edits");
            }
        });
        self.browser.kinds[kind].raw_expanded
    }

    /// Unsaved raw XML edits belong to this file.
    pub(super) fn raw_dirty_for(&self, entry: &IndexedFile) -> bool {
        self.files.dirty()
            && self
                .files
                .detail_entry
                .as_ref()
                .is_some_and(|d| d.same_location(entry))
    }

    /// Unsaved raw edits belong to a file of this kind
    /// (unload guard: freeing the kind must not strand
    /// them in the shared detail slot).
    pub(super) fn raw_dirty_for_kind(&self, kind: BrowserKind) -> bool {
        if !self.files.dirty() {
            return false;
        }
        let Some(detail) = &self.files.detail_entry else {
            return false;
        };
        let inner = &detail.inner;
        match kind {
            BrowserKind::Materials => modforge_core::util::ends_with_ignore_case(inner, ".mtl"),
            BrowserKind::Adb => modforge_core::util::ends_with_ignore_case(inner, ".adb"),
            BrowserKind::Scripts => modforge_core::util::ends_with_ignore_case(inner, ".ent"),
            _ => false,
        }
    }

    /// Unsaved typed-editor edits (Materials/ADB entry, or
    /// the Scripts entity form) belong to this file: a raw
    /// save would be overwritten by the typed save (or
    /// overwrite it), so raw save refuses until one side
    /// is saved/discarded.
    fn typed_dirty_for(&self, entry: &IndexedFile) -> bool {
        let same = |inner: &str, loose: &Option<PathBuf>, pak: &Option<PathBuf>| {
            modforge_core::util::eq_ignore_case(inner, &entry.inner)
                && loose == &entry.loose
                && pak.as_deref() == entry.pak.as_deref().map(|v| &**v)
        };
        self.materials
            .entries
            .iter()
            .any(|e| e.dirty() && same(&e.collected.inner, &e.collected.loose, &e.collected.pak))
            || self.adb.entries.iter().any(|e| {
                e.dirty() && same(&e.collected.inner, &e.collected.loose, &e.collected.pak)
            })
            || self.scripts_entity_form_dirty(entry)
    }

    fn scripts_entity_form_dirty(&self, entry: &IndexedFile) -> bool {
        let Some(ent) = self
            .entity_index()
            .and_then(|i| self.scripts.entities.get(i))
        else {
            return false;
        };
        if !modforge_core::util::eq_ignore_case(&ent.inner, &entry.inner) {
            return false;
        }
        let script = modforge_core::entities::normalize_script_path(&self.scripts.entity_script);
        self.scripts.entity_name.trim() != ent.name
            || script != ent.script
            || self.scripts.entity_invisible != ent.invisible
    }

    /// Make sure the detail slot holds (or is loading)
    /// this entry in the wanted form. False only when
    /// dirty raw edits for another file block replacing
    /// the slot — those are never silently discarded.
    fn ensure_file_detail(
        &mut self,
        target: FilesTarget,
        entry: &IndexedFile,
        hex_only: bool,
    ) -> bool {
        let state = self.files_state(target);
        let is_entry = state
            .detail_entry
            .as_ref()
            .is_some_and(|d| d.same_location(entry));
        if is_entry
            && state
                .detail
                .as_ref()
                .is_some_and(|d| d.hex_only == hex_only)
        {
            return true;
        }
        if state
            .detail_pending
            .as_deref()
            .is_some_and(|l| entry.location_eq(l))
        {
            // A load for this entry is already running; if
            // it lands in the other form (hex vs normal),
            // the next frame respawns the wanted one.
            return true;
        }
        if state.dirty() {
            return false;
        }
        self.spawn_file_detail(target, entry.clone(), hex_only);
        true
    }

    fn spawn_file_detail(&mut self, target: FilesTarget, entry: IndexedFile, hex_only: bool) {
        let state = self.files_state_mut(target);
        state.drafts.clear();
        state.detail = None;
        let location = entry.location();
        state.detail_entry = Some(entry.clone());
        state.detail_pending = Some(location.clone());
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            let detail = build_file_detail(&entry, hex_only);
            let _ = tx.send(JobMsg::FileDetailLoaded(target, location, Box::new(detail)));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    /// Files/Textures detail: header, typed preview
    /// (Files) or DDS preview (Textures), file actions,
    /// then the collapsible raw section. One detail pane,
    /// no mode: expanding Raw never touches the list,
    /// search or selection.
    fn file_detail_entry(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        target: FilesTarget,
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
        if let Some(detail) = &self.files_state(target).detail {
            warning_line(ui, "Novel shapes", &detail.novel);
            if let Some(xml) = &detail.xml {
                warning_line(ui, "Edited save will drop/move", &xml.lossy);
            }
        }
        let is_dds = modforge_core::files::split_dds_base(&entry.inner).is_some();
        if textures && is_dds {
            self.texture_preview_ui(ui, target, entry);
        } else if self.browser.kind == BrowserKind::Files {
            self.typed_preview_ui(ui, target, entry);
        }
        let action = self.file_actions_ui(ui, target, entry, RawActions::Full, false);
        self.handle_file_action(ui, target, entry, action.as_ref());
        let kind = self.browser.kind;
        let raw_dirty = self.files_state(target).dirty()
            && self
                .files_state(target)
                .detail_entry
                .as_ref()
                .is_some_and(|d| d.same_location(entry));
        // The old Generic view is this same detail with
        // the raw body already open (until the toggle is
        // deleted); every other detail collapses it.
        if self.browser.view == crate::app::BrowserView::Generic
            || self.raw_header_ui(ui, kind, raw_dirty)
        {
            if self.ensure_file_detail(target, entry, false) {
                // Split DDS: list the set parts above the
                // hex of the selected part; clone/extract
                // still carry the whole set.
                let parts: Option<Vec<String>> = is_dds.then(|| {
                    clone_set(&self.files_state(target).entries, entry)
                        .iter()
                        .map(|part| {
                            format!(
                                "{} · {}",
                                part.inner,
                                modforge_core::util::human_bytes(part.size)
                            )
                        })
                        .collect()
                });
                self.raw_body_ui(ui, height, target, entry, parts.as_deref());
            } else {
                muted_label(
                    ui,
                    "Unsaved raw edits for another file — save or discard them first.",
                );
            }
        }
    }

    /// Typed preview in the Files detail: what the file
    /// is, without leaving Files. Real typed editing
    /// stays in the kind editor (Open in … editor above)
    /// — one editor owner per kind, no second dirty path.
    /// Summaries derive from the loaded detail each frame,
    /// so raw XML edits update them live.
    fn typed_preview_ui(&mut self, ui: &mut egui::Ui, target: FilesTarget, entry: &IndexedFile) {
        let Some(kind) = super::browser::specific_kind_for(&entry.inner) else {
            return;
        };
        match kind {
            BrowserKind::Textures
                if modforge_core::files::split_dds_base(&entry.inner).is_some() =>
            {
                self.texture_preview_ui(ui, target, entry);
            }
            BrowserKind::Audio if modforge_core::audio::is_playable_audio(&entry.inner) => {
                let audio = modforge_core::audio::CollectedAudio {
                    inner: entry.inner.clone(),
                    source: entry.source.to_string(),
                    pak: entry.pak.as_deref().cloned(),
                    loose: entry.loose.clone(),
                    size: entry.size,
                };
                self.audio_player_bar(ui, &audio);
            }
            BrowserKind::Audio => {
                muted_small(
                    ui,
                    "Audio bank/container — the player decodes .ogg/.wav only; \
                     clone/extract below still work.",
                );
            }
            BrowserKind::Scripts
                if modforge_core::util::ends_with_ignore_case(&entry.inner, ".lua") =>
            {
                muted_small(
                    ui,
                    "Lua script — Open in Scripts editor to edit it; the raw text is below.",
                );
            }
            _ => {
                // XML kinds: summary of the parsed document
                // (root, key attributes, child shape), or
                // the loading state while the worker reads.
                let detail = self.files_state(target).detail.as_ref();
                match detail.and_then(|d| d.xml.as_ref()) {
                    Some(xml) => {
                        for line in xml_summary_lines(kind, &xml.root) {
                            muted_small(ui, line);
                        }
                    }
                    None if detail.is_none() => {
                        muted_small(ui, "Loading preview…");
                    }
                    None => {
                        muted_small(
                            ui,
                            format!(
                                "{} file — Open in {} editor for the typed view.",
                                entry.kind(),
                                self.t(kind.title_key())
                            ),
                        );
                    }
                }
            }
        }
    }

    /// File action row: save/copy for XML, Open in …
    /// editor (never a jump to the kind already shown),
    /// copy path, clone/extract. Clone/extract disable
    /// while typed edits for this file are unsaved —
    /// they would copy the saved file, not the edits.
    fn file_actions_ui(
        &mut self,
        ui: &mut egui::Ui,
        target: FilesTarget,
        entry: &IndexedFile,
        actions: RawActions,
        typed_dirty: bool,
    ) -> Option<FileAction> {
        let mut action: Option<FileAction> = None;
        ui.horizontal_wrapped(|ui| {
            let dirty = self.files_state(target).dirty()
                && self
                    .files_state(target)
                    .detail_entry
                    .as_ref()
                    .is_some_and(|d| d.same_location(entry));
            let has_xml = self
                .files_state(target)
                .detail_entry
                .as_ref()
                .is_some_and(|d| d.same_location(entry))
                && self
                    .files_state(target)
                    .detail
                    .as_ref()
                    .is_some_and(|d| d.xml.is_some());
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
                && kind != self.browser.kind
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
            if actions == RawActions::Full {
                let mut clone_mod = self.files_state(target).clone_mod;
                self.mod_selector(ui, "files_clone_mod", &mut clone_mod, false, None);
                self.files_state_mut(target).clone_mod = clone_mod;
                let clone = ui.add_enabled(
                    clone_mod.is_some() && !typed_dirty,
                    egui::Button::new("Clone into mod"),
                );
                let clone = if typed_dirty {
                    clone.on_hover_text("Save the typed edits first — clone copies the saved file")
                } else {
                    clone.on_hover_text(
                        "Copy to <mod>/Data/<inner path> (edited XML clones the edited text)",
                    )
                };
                if clone.clicked() {
                    action = Some(FileAction::Clone);
                }
            }
            let extract = ui.add_enabled(!typed_dirty, egui::Button::new("Extract to…"));
            let extract = if typed_dirty {
                extract.on_hover_text("Save the typed edits first — extract copies the saved file")
            } else {
                extract
            };
            if extract.clicked() {
                action = Some(FileAction::Extract);
            }
            if has_xml && let Some(detail) = &mut self.files_state_mut(target).detail {
                ui.checkbox(&mut detail.show_raw, "Raw XML");
            }
        });
        action
    }

    fn handle_file_action(
        &mut self,
        ui: &egui::Ui,
        target: FilesTarget,
        entry: &IndexedFile,
        action: Option<&FileAction>,
    ) {
        match action {
            Some(FileAction::OpenSpecific) => self.open_specific(entry),
            Some(FileAction::Save) => self.save_file_xml_entry(target, entry),
            Some(FileAction::SaveAs) => self.save_file_xml_as_entry(target, entry),
            Some(FileAction::CopyXml) => {
                // Only the detail's own entry: copying another
                // kind's raw XML under this file's name
                // would misattribute it.
                let detail_is_entry = self
                    .files_state(target)
                    .detail_entry
                    .as_ref()
                    .is_some_and(|d| d.same_location(entry));
                if detail_is_entry
                    && let Some(xml) = self
                        .files_state(target)
                        .detail
                        .as_ref()
                        .and_then(|d| d.xml.as_ref())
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
            Some(FileAction::Clone) => self.clone_file_entry(target, entry),
            Some(FileAction::Extract) => self.extract_file_entry(target, entry),
            None => {}
        }
    }

    /// Raw body: loading placeholder while the worker
    /// reads/parses, then the XML tree / text / hex in
    /// its own scroll area (the detail column's scroll,
    /// like the typed editors beside it).
    fn raw_body_ui(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        target: FilesTarget,
        entry: &IndexedFile,
        parts: Option<&[String]>,
    ) {
        if self.files_state(target).detail.is_none()
            && self.files_state(target).detail_pending.is_some()
        {
            loading_placeholder(ui, height.min(320.0));
            return;
        }
        if let Some(parts) = parts {
            muted_small(
                ui,
                format!(
                    "Split-DDS set ({} part(s)); clone/extract carry the whole set:",
                    parts.len()
                ),
            );
            for part in parts {
                muted_small(ui, format!("  {part}"));
            }
        }
        egui::ScrollArea::vertical()
            .id_salt(("file_detail", target.is_textures()))
            .auto_shrink([false, false])
            .max_height(height)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.file_detail_body(ui, target, entry);
            });
    }

    fn file_detail_body(&mut self, ui: &mut egui::Ui, target: FilesTarget, entry: &IndexedFile) {
        let state = self.files_state_mut(target);
        let Some(detail) = &mut state.detail else {
            return;
        };
        if let Some(xml) = &mut detail.xml
            && !detail.show_raw
        {
            let mut drafts = std::mem::take(&mut state.drafts);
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
            state.drafts = drafts;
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
                    if state.hex_chunk_kb == 0 {
                        state.hex_chunk_kb = 64;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Load next").clicked() {
                            load_more = true;
                        }
                        ui.add(
                            egui::DragValue::new(&mut state.hex_chunk_kb)
                                .range(1..=65536)
                                .suffix(" KB"),
                        );
                    });
                }
            }
            FilePreview::Note(text) => muted_label(ui, text.clone()),
        }
        if load_more {
            self.load_more_hex(target, entry);
        }
    }

    /// DDS preview block for the Browser Textures kind:
    /// decoded image (split set assembled), dimensions, and
    /// convert-to-PNG. Decode happens once per selected
    /// location and is cached (failures included); selecting
    /// is the deliberate trigger, like the hex/text preview.
    fn texture_preview_ui(&mut self, ui: &mut egui::Ui, target: FilesTarget, entry: &IndexedFile) {
        self.ensure_texture_preview(target, entry);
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
            self.save_texture_png(target, entry);
        }
    }

    fn ensure_texture_preview(&mut self, target: FilesTarget, entry: &IndexedFile) {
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
        let set = clone_set(&self.files_state(target).entries, entry);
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
    fn save_texture_png(&self, target: FilesTarget, entry: &IndexedFile) {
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
        let set = clone_set(&self.files_state(target).entries, entry);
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
    pub fn load_files_source(
        &mut self,
        target: FilesTarget,
        kind: BrowserKind,
        slot: ListSlot,
        source: &PageSource,
    ) {
        self.list_state_mut(kind, slot).pending_source = Some(source.clone());
        if let Some((path, label)) = self.resolve_load_source(source) {
            self.load_files_from(target, kind, slot, path, label);
        }
    }

    pub fn load_files_from(
        &mut self,
        target: FilesTarget,
        kind: BrowserKind,
        slot: ListSlot,
        path: PathBuf,
        label: String,
    ) {
        let dirty = self.files_state(target).dirty();
        let discard_confirmed = self.discard_confirmed;
        {
            let list = self.list_state_mut(kind, slot);
            super::take_pending_source(
                &mut list.pending_source,
                &mut list.pointed,
                dirty,
                discard_confirmed,
            );
        };
        if dirty && !self.discard_confirmed {
            self.confirm_discard(crate::app::PendingDiscard::LoadFiles(
                path, label, target, kind, slot,
            ));
            return;
        }
        // loaded_source is set when the result lands (payload
        // carries the source): marking it here stranded the
        // page loaded-but-empty when spawn was busy-refused.
        let source = self.list_state(kind, slot).pointed.clone();
        // Fingerprint of the confirmed-discarded dirty state:
        // dirty flags stay set until the load lands and
        // matches, so a refused/failed spawn loses nothing.
        let discard_fingerprint = if self.discard_confirmed {
            self.files_state(target).dirty_fingerprint()
        } else {
            None
        };
        match target {
            FilesTarget::Shared => {
                crate::jobs::spawn_gated!(self, self.files.load_gate, source, |token, tx| {
                    let (entries, skipped) = collect_file_index(&path);
                    let _ = tx.send(JobMsg::FilesLoaded(
                        target,
                        token,
                        label,
                        entries,
                        skipped,
                        discard_fingerprint,
                    ));
                });
            }
            FilesTarget::Textures => {
                crate::jobs::spawn_gated!(self, self.textures.load_gate, source, |token, tx| {
                    let (entries, skipped) = collect_file_index(&path);
                    let _ = tx.send(JobMsg::FilesLoaded(
                        target,
                        token,
                        label,
                        entries,
                        skipped,
                        discard_fingerprint,
                    ));
                });
            }
        }
    }

    /// Select a file: preview/detail parses on a plain worker
    /// thread (placeholder + spinner meanwhile, stale results
    /// dropped), never on the click frame. Dirty XML asks
    /// before being discarded.
    pub fn open_file(
        &mut self,
        target: FilesTarget,
        kind: BrowserKind,
        slot: ListSlot,
        index: usize,
    ) {
        if self.files_state(target).dirty() && !self.discard_confirmed {
            let (source, inner) = self
                .files_state(target)
                .entries
                .get(index)
                .map(|entry| (entry.source.to_string(), entry.inner.clone()))
                .unwrap_or_default();
            self.confirm_discard(crate::app::PendingDiscard::OpenFile(
                index, target, kind, slot, source, inner,
            ));
            return;
        }
        let Some(entry) = self.files_state(target).entries.get(index).cloned() else {
            return;
        };
        self.list_state_mut(kind, slot).set_selection(
            crate::app::SelectionId::file(&entry.inner, &entry.source),
            index,
        );
        self.spawn_file_detail(target, entry, false);
    }

    /// Page more binary bytes into the hex preview (chunk size
    /// from the shared KB input, kept across clicks/files).
    fn load_more_hex(&mut self, target: FilesTarget, entry: &IndexedFile) {
        let entry = entry.clone();
        let loaded = match self.files_state(target).detail.as_ref().map(|d| &d.preview) {
            Some(FilePreview::Hex { loaded, .. }) => *loaded,
            _ => return,
        };
        let chunk = self.files_state(target).hex_chunk_kb.max(1) * 1024;
        let byte_target = (loaded + chunk) as u64;
        match read_indexed_prefix(&entry, byte_target) {
            Ok(bytes) => {
                if let Some(detail) = &mut self.files_state_mut(target).detail {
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
    pub fn save_file_xml(&mut self, target: FilesTarget) {
        // The detail's own entry, not the Files selection:
        // in a kind's raw section the detail is that kind's
        // file while `selected` still points at the Files
        // list — saving through it overwrote a different file.
        let Some(entry) = self.files_state(target).detail_entry.clone() else {
            return;
        };
        self.save_file_xml_entry(target, &entry);
    }

    fn save_file_xml_entry(&mut self, target: FilesTarget, entry: &IndexedFile) {
        // Never write the detail text into a different file
        // than the one it was loaded from.
        if !self
            .files_state(target)
            .detail_entry
            .as_ref()
            .is_some_and(|d| d.same_location(entry))
        {
            return;
        }
        if self.typed_dirty_for(entry) {
            self.warn(
                "Unsaved typed edits for this file — save or discard them before saving raw XML."
                    .to_owned(),
            );
            return;
        }
        let entry = entry.clone();
        let Some(path) = entry.loose.clone() else {
            self.warn("This file is inside a pak — use Save as… or Clone into mod.".to_owned());
            return;
        };
        let Some(detail) = &mut self.files_state_mut(target).detail else {
            return;
        };
        if !detail.dirty {
            return;
        }
        let Some(text) = detail.xml.as_ref().map(GenericXml::serialize) else {
            return;
        };
        let saved = match modforge_core::util::write_xml(&text, &path) {
            Ok(()) => {
                detail.saved_text = Some(text);
                detail.dirty = false;
                let lossy = detail
                    .xml
                    .as_mut()
                    .map(|xml| std::mem::take(&mut xml.lossy))
                    .unwrap_or_default();
                self.success(super::EntrySave::saved_message(&path, &lossy));
                true
            }
            Err(e) => {
                self.error(format!("Cannot save {}: {e}", path.display()));
                false
            }
        };
        if saved {
            self.after_raw_save(&entry);
        }
    }

    /// A raw XML save changed the file under its typed
    /// editor: drop derived previews (the raw detail
    /// re-reads) and reload the typed kind when it is
    /// already loaded from the pointed source and clean,
    /// so its form shows the saved version instead of
    /// silently overwriting it on the next typed save.
    /// Never loads an unloaded kind.
    fn after_raw_save(&mut self, entry: &IndexedFile) {
        self.invalidate_previews();
        match super::browser::specific_kind_for(&entry.inner) {
            Some(BrowserKind::Materials)
                if !self.materials.dirty
                    && self.materials.loaded_source.is_some()
                    && self.materials.loaded_source
                        == Some(
                            self.browser.kinds[BrowserKind::Materials]
                                .list
                                .pointed
                                .clone(),
                        ) =>
            {
                let source = self.browser.kinds[BrowserKind::Materials]
                    .list
                    .pointed
                    .clone();
                self.load_materials_source(&source);
            }
            Some(BrowserKind::Adb)
                if !self.adb.dirty
                    && self.adb.loaded_source.is_some()
                    && self.adb.loaded_source
                        == Some(self.browser.kinds[BrowserKind::Adb].list.pointed.clone()) =>
            {
                let source = self.browser.kinds[BrowserKind::Adb].list.pointed.clone();
                self.load_adb_source(&source);
            }
            Some(BrowserKind::Scripts)
                if modforge_core::util::ends_with_ignore_case(&entry.inner, ".ent")
                    && !self.scripts.dirty
                    && self.scripts_loaded() =>
            {
                self.scripts_reload_with(
                    Some(super::ScriptsAfterLoad::ReselectEntity(entry.inner.clone())),
                    true,
                );
            }
            _ => {}
        }
    }

    fn save_file_xml_as_entry(&mut self, target: FilesTarget, entry: &IndexedFile) {
        // Same guard as Save: the detail text belongs to
        // detail_entry, never to a different pane entry.
        if !self
            .files_state(target)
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
        let Some(detail) = &mut self.files_state_mut(target).detail else {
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
        let saved_in_place = match written {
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
                entry.loose.as_deref() == Some(path.as_path())
            }
            Err(e) => {
                self.error(format!("Cannot save {}: {e}", path.display()));
                false
            }
        };
        if saved_in_place {
            self.after_raw_save(&entry);
        }
    }

    /// Bytes a clone/extract writes: edited XML when the
    /// dirty detail belongs to this entry, else the file's
    /// raw bytes. The raw detail slot is shared across kinds,
    /// so a dirty detail for file A must never clone/extract
    /// into file B's inner path (it did: no location check).
    pub(crate) fn entry_bytes(
        &mut self,
        target: FilesTarget,
        entry: &IndexedFile,
    ) -> Option<(IndexedFile, Vec<u8>)> {
        let entry = entry.clone();
        let detail_is_entry = self
            .files_state(target)
            .detail_entry
            .as_ref()
            .is_some_and(|d| d.same_location(&entry));
        if let Some(detail) = &self.files_state(target).detail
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
                .files_state(target)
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
    fn entry_set_bytes(
        &mut self,
        target: FilesTarget,
        entry: &IndexedFile,
    ) -> Option<(IndexedFile, ClonePayload)> {
        let (entry, bytes) = self.entry_bytes(target, entry)?;
        let mut bytes = Some(bytes);
        let set = clone_set(&self.files_state(target).entries, &entry);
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

    fn clone_file_entry(&mut self, target: FilesTarget, entry: &IndexedFile) {
        let Some(mod_index) = self.files_state(target).clone_mod else {
            return;
        };
        let Some((entry, files)) = self.entry_set_bytes(target, entry) else {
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
        self.write_preserving_confirmed(target, base, files, done);
    }

    fn extract_file_entry(&mut self, target: FilesTarget, entry: &IndexedFile) {
        let Some((entry, files)) = self.entry_set_bytes(target, entry) else {
            return;
        };
        let Some(dir) = pick_folder() else {
            return;
        };
        let done = format!("Extracted {} to {}", entry.inner, dir.display());
        self.write_preserving_confirmed(target, dir, files, done);
    }

    fn write_preserving_confirmed(
        &mut self,
        target: FilesTarget,
        base: PathBuf,
        files: ClonePayload,
        done_message: String,
    ) {
        let pending = PendingFileWrite {
            base,
            files,
            done_message,
        };
        if let Some(existing) = pending.existing_target() {
            let count = pending.files.len();
            self.files_state_mut(target).pending_write = Some(pending);
            self.confirm(
                "Overwrite existing file?".to_owned(),
                if count > 1 {
                    format!(
                        "{} already exists. Overwrite the whole set ({count} files)?",
                        existing.display()
                    )
                } else {
                    format!("{} already exists. Overwrite it?", existing.display())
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

    pub fn run_pending_file_write(&mut self, target: FilesTarget) {
        let mut pending = self.files_state_mut(target).pending_write.take();
        self.finish_pending_write(&mut pending);
    }
}

/// Read + parse one file's preview/detail. Runs on a worker
/// thread (see `open_file`); pure given the indexed entry.
fn build_file_detail(entry: &IndexedFile, hex_only: bool) -> FileDetail {
    let note = |preview| FileDetail {
        preview,
        xml: None,
        novel: Vec::new(),
        saved_text: None,
        dirty: false,
        show_raw: false,
        hex_only,
    };
    if hex_only {
        // Lua raw section: hex of the saved file, paged
        // with Load next like any binary preview.
        let preview = match read_indexed_prefix(entry, 512) {
            Ok(bytes) => FilePreview::Hex {
                loaded: bytes.len(),
                text: hex_dump(&bytes),
            },
            Err(e) => FilePreview::Note(format!("Cannot read: {e}")),
        };
        return note(preview);
    }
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
                hex_only,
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

/// Which file actions a raw section renders above its
/// header. `ExtractCopyOnly` is for kinds whose typed
/// detail already clones correctly (ADB: typed-edited
/// bytes, `Data/` prefix stripped) — a second clone
/// button copying the saved file would be a trap.
/// One kind detail's raw section parameters.
#[derive(Debug, Clone, Copy)]
pub(super) struct RawSection {
    pub kind: BrowserKind,
    pub height: f32,
    pub hex_only: bool,
    pub actions: RawActions,
    pub typed_dirty: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RawActions {
    Full,
    ExtractCopyOnly,
    None,
}

/// Bounded typed summary of an XML file for the Files
/// preview: root + key attributes, then the child shape
/// (material textures / ADB section counts / table rows).
/// Deterministic order; derived from the parsed detail,
/// so raw edits update it live.
fn xml_summary_lines(kind: BrowserKind, root: &XmlNode) -> Vec<String> {
    let mut lines = Vec::new();
    let attrs: Vec<String> = root
        .attrs
        .iter()
        .take(6)
        .map(|(name, value)| format!("{name}=\"{value}\""))
        .collect();
    lines.push(if attrs.is_empty() {
        format!("<{}>", root.tag)
    } else {
        format!("<{} {}>", root.tag, attrs.join(" "))
    });
    if kind == BrowserKind::Materials {
        let mut textures: Vec<String> = Vec::new();
        fn collect_textures(node: &XmlNode, out: &mut Vec<String>) {
            if node.tag.eq_ignore_ascii_case("Texture") {
                let map = node.attr("Map").unwrap_or("?");
                let file = node.attr("File").unwrap_or("");
                if !file.is_empty() {
                    out.push(format!("{map}: {file}"));
                }
            }
            for child in &node.children {
                collect_textures(child, out);
            }
        }
        collect_textures(root, &mut textures);
        let total = textures.len();
        lines.extend(textures.into_iter().take(12));
        if total > 12 {
            lines.push(format!("… and {} more texture(s)", total - 12));
        }
    } else {
        // Child tag counts, sorted by tag (never
        // collection iteration order).
        let mut counts: Vec<(&str, usize)> = Vec::new();
        for child in &root.children {
            match counts.iter_mut().find(|(tag, _)| *tag == child.tag) {
                Some((_, count)) => *count += 1,
                None => counts.push((&child.tag, 1)),
            }
        }
        counts.sort_by(|a, b| a.0.cmp(b.0));
        if !counts.is_empty() {
            lines.push(
                counts
                    .iter()
                    .map(|(tag, count)| format!("{tag} ×{count}"))
                    .collect::<Vec<_>>()
                    .join(" · "),
            );
        }
    }
    lines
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
