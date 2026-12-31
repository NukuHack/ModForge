//! Files body (Browser Files/Textures kinds, plus the raw
//! file section every kind detail shares): browse/search
//! every file in the game Data
//! paks (or a mod folder), preview it, edit XML structurally,
//! and clone/extract it preserving its inner path. Indexing reads
//! pak central directories only; a file's bytes are read on
//! selection. Nothing loads on page open or selector change —
//! the Load button, Settings Load now, or the startup toggle.

use super::{
    attr_rows, combo_value, detail_column_ui, form_text_toggle, kind_count, kind_status_line,
    list_column_ui, list_selectable, list_width, loading_placeholder, mod_folder, muted_label,
    muted_small, pick_folder, related_row, search_field, text_buffer_ui, truncated_label,
    vscroll_rows, warning_line, App, BrowserKind, FileDetail, FilePreview, FilesTarget,
    ItemTextureRef, JobMsg, MaterialTextureRef, PageSource, PathBuf, PendingFileWrite, TextBuffer,
    TextureRefsCache, TextureRefsKey, ACCENT, LOAD_NOTE, MUTED, WARNING,
};
use modforge_core::files::{
    clone_set, collect_file_index, read_indexed, read_indexed_prefix, same_texture_set,
    texture_set_rows, GenericXml, IndexedFile, TextureSetRow, TypeFilter,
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
    /// Files list/detail body (Files and Textures kinds;
    /// `textures` marks the Textures kind, whose typed
    /// section is the DDS preview). The Browser scaffold
    /// owns the heading above this body.
    pub(super) fn files_page(
        &mut self,
        ui: &mut egui::Ui,
        target: FilesTarget,
        kind: BrowserKind,
        textures: bool,
    ) {
        let key = self.list_keyboard(ui, kind);
        let open = self.kind_toolbar_row(
            ui,
            kind,
            &super::KindToolbar {
                selector_id: "files_mod",
                search_hint: "filter path",
                search_width: 240.0,
                search_id: "files_search",
                file_filter: ("Files", &["pak", "zip"]),
            },
            |app, ui| {
                search_field(
                    ui,
                    &mut app.browser.kinds[kind].list.type_filter,
                    "type/ext (xml, dds, Lua…)",
                    150.0,
                    None,
                );
            },
        );
        if let Some(path) = open {
            let label = path.display().to_string();
            self.load_files_from(target, kind, path, label);
        }
        // Filtered indices cached by (search, type filter).
        // The type subset is cached separately: with the
        // Textures preset ("dds,dds.*,tif,tiff") search keystrokes scan
        // only textures, not the full ~1M-file index. Large
        // subsets filter in parallel chunks; typing that
        // extends the previous search rescans only the
        // previous result. Caches live on the index state,
        // keyed by this list's search/type text.
        let search = self.browser.kinds[kind].list.search.clone();
        let type_filter = self.browser.kinds[kind].list.type_filter.clone();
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
                state.texture_rows_cache = None;
                state.texture_total_cache = None;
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
                state.texture_rows_cache = None;
            }
            // Textures: one row per split set. Collapse once
            // per (search, type) change and cache; the total
            // counts sets of the type subset, not parts.
            if textures {
                if state
                    .texture_total_cache
                    .as_ref()
                    .is_none_or(|(key, _)| *key != type_filter)
                {
                    let subset: Vec<usize> = state
                        .type_cache
                        .as_ref()
                        .map_or_else(Vec::new, |(_, subset)| subset.to_vec());
                    let total = texture_set_rows(&state.entries, &subset).len();
                    state.texture_total_cache = Some((type_filter.clone(), total));
                }
                if state
                    .texture_rows_cache
                    .as_ref()
                    .is_none_or(|(key, _)| key.0 != search || key.1 != type_filter)
                {
                    let filtered: Vec<usize> = state
                        .filter_cache
                        .as_ref()
                        .map_or_else(Vec::new, |(_, indices)| indices.to_vec());
                    let rows: std::sync::Arc<[TextureSetRow]> =
                        texture_set_rows(&state.entries, &filtered).into();
                    state.texture_rows_cache = Some(((search, type_filter), rows));
                }
            }
        }

        let list_height = self.browser_list_height();
        let pointed = self.browser.kinds[kind].list.pointed.clone();
        let loaded = self.index_load_state(target, &pointed).is_loaded();
        let loading = self.files_state(target).load_gate.is_loading() || self.busy.is_some();
        let noun = if textures { "textures" } else { "files" };
        // Display rows: filtered indices (Files), or one
        // representative per split set (Textures).
        let texture_rows: Option<std::sync::Arc<[TextureSetRow]>> = if textures {
            self.files_state(target)
                .texture_rows_cache
                .as_ref()
                .map(|(_, rows)| rows.clone())
        } else {
            None
        };
        let indices: super::IndexRows = match &texture_rows {
            Some(rows) => rows
                .iter()
                .map(|row| row.representative)
                .collect::<Vec<_>>()
                .into(),
            None => self
                .files_state(target)
                .filter_cache
                .as_ref()
                .map_or_else(|| std::sync::Arc::from([]), |(_, indices)| indices.clone()),
        };
        let total = if textures {
            self.files_state(target)
                .texture_total_cache
                .as_ref()
                .map_or(0, |(_, total)| *total)
        } else {
            self.files_state(target)
                .type_cache
                .as_ref()
                .map_or(0, |(_, subset)| subset.len())
        };
        // Selection may sit on a part (goto); its row is
        // the set representative.
        let selected_rep = if textures {
            let entries = &self.files_state(target).entries;
            self.selected_index(kind).and_then(|selected| {
                let entry = entries.get(selected)?;
                // Main/raster selections are their own row
                // representative (row clicks, most gotos);
                // only a part selection scans for its set.
                let is_part = matches!(
                    modforge_core::tex::set::part_kind(&entry.inner),
                    Some((_, kind)) if !matches!(
                        kind,
                        modforge_core::tex::set::PartKind::Main
                    )
                );
                if !is_part {
                    return Some(selected);
                }
                texture_rows.as_ref()?.iter().find_map(|row| {
                    entries
                        .get(row.representative)
                        .is_some_and(|rep| same_texture_set(rep, entry))
                        .then_some(row.representative)
                })
            })
        } else {
            self.selected_index(kind)
        };
        let status = self.kind_status_text(
            loaded,
            &pointed,
            &self.files_state(target).source_label,
            self.files_state(target).loaded_source.as_ref(),
            &kind_count(indices.len(), total, noun),
            self.files_state(target).dirty(),
        );
        kind_status_line(ui, Some((status.as_str(), MUTED)));
        if textures {
            self.texture_bulk_row(ui, target, loaded, indices.len());
        }
        let (mut select, enter) = if loaded {
            self.list_key_step(key, &indices, selected_rep, "files_list", 24.0, list_height)
        } else {
            (None, false)
        };
        let keyboard_select = select.is_some();
        let mut load_clicked = false;
        let scroll = self.take_list_scroll("files_list");
        let mut visible = 0..0;
        // List thumbnails (Textures): visible rows collect
        // decode wants here; workers spawn after the list
        // renders, so off-screen rows never decode.
        let thumb_wanted: std::cell::RefCell<Vec<IndexedFile>> =
            std::cell::RefCell::new(Vec::new());
        let thumb_hover = if textures {
            self.t("ui_tex_thumbnail_hover")
        } else {
            String::new()
        };
        ui.horizontal_top(|ui| {
            let list_width = list_width(ui);
            list_column_ui(ui, list_width, |ui| {
                let state = match target {
                    FilesTarget::Shared => &self.files,
                    FilesTarget::Textures => &self.textures,
                };
                let entries = &state.entries;
                let selected = selected_rep;
                let indices: &[usize] = &indices;
                let texture_rows = texture_rows.as_deref();
                if self.list_load_prompt(
                    ui,
                    loaded,
                    loading,
                    if textures {
                        "Load textures"
                    } else {
                        "Load files"
                    },
                    LOAD_NOTE,
                    indices.is_empty(),
                    total,
                    noun,
                ) {
                    load_clicked = true;
                }
                let row_count = if loaded { indices.len() } else { 0 };
                vscroll_rows(
                    ui,
                    "files_list",
                    list_height,
                    scroll,
                    24.0,
                    row_count,
                    &mut visible,
                    |ui, range| {
                        for pos in range {
                            let idx = indices[pos];
                            let entry = &entries[idx];
                            // Textures rows name the set base
                            // and total every part present.
                            let row = texture_rows.and_then(|rows| rows.get(pos));
                            let label = match row {
                                Some(_) => modforge_core::tex::set::part_kind(&entry.inner)
                                    .map_or(entry.inner.as_str(), |(base, _)| base),
                                None => entry.inner.as_str(),
                            };
                            ui.horizontal(|ui| {
                                let full = entry.location();
                                // Fixed 20px thumbnail cell on
                                // Textures rows (placeholder
                                // until the worker lands), so
                                // layout never shifts.
                                let label_width = if texture_rows.is_some() {
                                    let location = entry.location();
                                    if let Some(handle) = self
                                        .browser
                                        .texture_thumbs
                                        .peek(&location)
                                        .and_then(|thumb| thumb.handle.as_ref())
                                    {
                                        ui.add(
                                            egui::Image::new(handle)
                                                .fit_to_exact_size(egui::vec2(20.0, 20.0)),
                                        )
                                        .on_hover_text(&thumb_hover);
                                    } else {
                                        let (rect, _) = ui.allocate_exact_size(
                                            egui::vec2(20.0, 20.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().rect_filled(
                                            rect,
                                            2.0,
                                            ui.visuals().extreme_bg_color,
                                        );
                                        if !self.browser.texture_thumbs.contains(&location) {
                                            thumb_wanted.borrow_mut().push(entry.clone());
                                        }
                                    }
                                    list_width - 174.0
                                } else {
                                    list_width - 150.0
                                };
                                if list_selectable(ui, selected == Some(idx), label, label_width)
                                    .on_hover_text(full)
                                    .clicked()
                                {
                                    select = Some(idx);
                                }
                                let source = match row {
                                    Some(row) if row.parts > 1 => format!(
                                        "{} · {} · {} parts",
                                        entry.source,
                                        modforge_core::util::human_bytes(row.total_size),
                                        row.parts
                                    ),
                                    Some(row) => format!(
                                        "{} · {}",
                                        entry.source,
                                        modforge_core::util::human_bytes(row.total_size)
                                    ),
                                    None => format!(
                                        "{} · {}",
                                        entry.source,
                                        modforge_core::util::human_bytes(entry.size)
                                    ),
                                };
                                truncated_label(
                                    ui,
                                    &source,
                                    142.0,
                                    egui::FontId::proportional(11.0),
                                    MUTED,
                                )
                                .on_hover_text(source);
                            });
                        }
                    },
                );
            });
            ui.separator();
            detail_column_ui(ui, "files_detail_scroll", |ui| {
                if loaded {
                    self.file_detail(ui, list_height, target, kind, textures);
                } else {
                    muted_label(ui, "Select a file to preview it.");
                }
            });
        });
        self.note_list_visible("files_list", visible);
        if textures {
            self.spawn_texture_thumbs(thumb_wanted.into_inner());
        }
        if load_clicked {
            self.load_files_source(target, kind, &pointed);
        }
        if let Some(idx) = select {
            self.open_file(target, kind, idx);
            if !keyboard_select {
                self.record_nav();
            }
        }
        if enter
            && let Some(entry) = self
                .selected_index(kind)
                .and_then(|i| self.files_state(target).entries.get(i).cloned())
        {
            // Enter: Open in … editor where one exists
            // (Files), else toggle the raw section
            // (Textures is already its editor).
            if !textures && super::browser::editor_kind_for(&entry.inner, &entry.source).is_some() {
                self.open_in_editor(&entry);
            } else {
                let expanded = self.browser.kinds[kind].raw_expanded;
                self.browser.kinds[kind].raw_expanded = !expanded;
            }
        }
    }

    /// Bulk export row (Textures kind): every filtered
    /// set to a chosen folder as PNG/TGA/TIFF, mirroring
    /// inner paths. Existing files are skipped and named
    /// in the report, never overwritten; failures continue
    /// per file and the summary modal counts
    /// exported/failed/skipped. Folder batch conversion
    /// (both directions) stays on the KCD Texture
    /// Exporter/Importer page.
    fn texture_bulk_row(
        &mut self,
        ui: &mut egui::Ui,
        target: FilesTarget,
        loaded: bool,
        set_count: usize,
    ) {
        use modforge_core::tex::convert::ImageFormat;
        let mut format = self.files_state(target).tex_export_format;
        let mut clicked = false;
        ui.horizontal_wrapped(|ui| {
            let bulk_label = self.t("ui_tex_bulk_done");
            combo_value(
                ui,
                "tex_bulk_format",
                &bulk_label,
                match format {
                    ImageFormat::Png => "PNG",
                    ImageFormat::Tga => "TGA",
                    ImageFormat::Tiff => "TIFF",
                },
                &mut format,
                [
                    (ImageFormat::Png, "PNG"),
                    (ImageFormat::Tga, "TGA"),
                    (ImageFormat::Tiff, "TIFF"),
                ],
            );
            if ui
                .add_enabled(
                    loaded && set_count > 0 && self.busy.is_none(),
                    egui::Button::new(format!(
                        "{} ({set_count})",
                        self.t("ui_tex_bulk_export")
                    )),
                )
                .on_hover_text(
                    "Export every filtered texture set to a folder (existing files skipped, failures reported per file)",
                )
                .clicked()
            {
                clicked = true;
            }
            if let Some((done, total)) = self.texture_job_progress {
                muted_small(ui, format!("{done}/{total}"));
            }
        });
        self.files_state_mut(target).tex_export_format = format;
        if !clicked {
            return;
        }
        let Some(folder) = pick_folder() else {
            return;
        };
        // Filtered entries (parts included) cloned for the
        // worker; grouping into sets happens there, once.
        let filtered: Vec<IndexedFile> = {
            let state = self.files_state(target);
            match &state.filter_cache {
                Some((_, indices)) => indices
                    .iter()
                    .filter_map(|&i| state.entries.get(i).cloned())
                    .collect(),
                None => Vec::new(),
            }
        };
        if filtered.is_empty() {
            return;
        }
        self.spawn_job("ui_loading", move |tx| {
            let indices: Vec<usize> = (0..filtered.len()).collect();
            let sets = modforge_core::files::texture_sets(&filtered, &indices);
            let total = sets.len();
            let (mut exported, mut failed, mut skipped) = (0usize, 0usize, 0usize);
            let mut lines: Vec<String> = Vec::new();
            for (done, set) in sets.iter().enumerate() {
                let _ = tx.send(JobMsg::TextureJobProgress(done, total));
                let Some(rep) = set.first() else { continue };
                let base_inner = modforge_core::tex::set::part_kind(&rep.inner)
                    .map_or_else(|| rep.inner.clone(), |(base, _)| base.to_owned());
                let stem = base_inner
                    .rsplit_once('.')
                    .map_or(base_inner.as_str(), |(stem, _)| stem);
                let dest_inner = format!("{stem}.{}", format.extension());
                let dest = match modforge_core::pak::check_write_under(
                    &folder,
                    &modforge_core::paths::canonical_inner_path(&dest_inner),
                ) {
                    Ok(dest) => dest,
                    Err(e) => {
                        failed += 1;
                        lines.push(format!("FAIL  {base_inner}: {e}"));
                        continue;
                    }
                };
                if dest.exists() {
                    skipped += 1;
                    lines.push(format!("SKIP  {} (exists)", dest.display()));
                    continue;
                }
                match export_texture_set(set, &rep.inner, format).and_then(|bytes| {
                    modforge_core::util::write_atomic(&dest, &bytes).map_err(|e| e.to_string())
                }) {
                    Ok(()) => exported += 1,
                    Err(e) => {
                        failed += 1;
                        lines.push(format!("FAIL  {base_inner}: {e}"));
                    }
                }
            }
            let _ = tx.send(JobMsg::TextureJobProgress(total, total));
            let mut body = format!(
                "{exported} exported, {failed} failed, {skipped} skipped (existing) \
                 of {total} filtered set(s) to {}",
                folder.display()
            );
            const LINE_CAP: usize = 100;
            for line in lines.iter().take(LINE_CAP) {
                body.push('\n');
                body.push_str(line);
            }
            if lines.len() > LINE_CAP {
                use std::fmt::Write as _;
                let _ = write!(
                    body,
                    "\n… and {} more failure(s)/skip(s) not shown",
                    lines.len() - LINE_CAP
                );
            }
            let _ = tx.send(JobMsg::TextureBulkDone(body));
        });
    }

    fn file_detail(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        target: FilesTarget,
        kind: BrowserKind,
        textures: bool,
    ) {
        let Some(selected) = self.selected_index(kind) else {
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
        self.raw_warnings_ui(ui, entry, typed_dirty);
        if expanded {
            self.raw_expanded_body_ui(ui, height, entry, hex_only);
        }
    }

    /// Dirty-ownership warnings shared by every raw
    /// section (plan §6): typed edits and raw edits for
    /// the same file guard each other, neither side is
    /// silently stale.
    fn raw_warnings_ui(&self, ui: &mut egui::Ui, entry: &IndexedFile, typed_dirty: bool) {
        if typed_dirty {
            ui.label(
                egui::RichText::new(
                    "Unsaved typed edits — the raw section shows the saved file; \
                     save the typed edits first.",
                )
                .color(WARNING)
                .size(12.0),
            );
        }
        if self.raw_dirty_for(entry) {
            ui.label(
                egui::RichText::new(
                    "Unsaved raw edits — the typed section still shows the saved \
                     version; save the raw edits to refresh it.",
                )
                .color(WARNING)
                .size(12.0),
            );
        }
    }

    /// Expanded raw body, or the discard prompt when dirty
    /// raw edits for another file occupy the shared detail
    /// slot (never silently replaced).
    fn raw_expanded_body_ui(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        entry: &IndexedFile,
        hex_only: bool,
    ) {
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
    /// Localization): the row's containing file opened at
    /// the row — XML tree with the row element highlighted
    /// and scrolled into view, editable under the same
    /// dirty rules as every other raw section. Expanding
    /// is the deliberate trigger: containing-file
    /// resolution and the detail parse both run on workers
    /// (placeholder meanwhile); a collapsed section
    /// resolves and loads nothing. The row list, search
    /// and selection stay exactly where they were — no
    /// jump to a Files list. A containing file that is not
    /// on disk, or no longer holds the row, says so
    /// instead of showing a namesake.
    pub(super) fn row_raw_section_ui(&mut self, ui: &mut egui::Ui, request: RowRawRequest<'_>) {
        let RowRawRequest {
            key,
            anchor,
            containing,
            typed_dirty,
            stale_note,
            resolve,
        } = request;
        let kind = key.kind();
        let dirty = self
            .browser
            .row_raw
            .as_ref()
            .filter(|state| state.key == key)
            .and_then(|state| state.entry())
            .is_some_and(|entry| self.raw_dirty_for(entry));
        if !self.raw_header_ui(ui, kind, dirty) {
            return;
        }
        // One resolution slot, keyed by row identity +
        // source: another row's expansion replaces it.
        if self
            .browser
            .row_raw
            .as_ref()
            .is_none_or(|state| state.key != key)
        {
            self.browser.row_raw = Some(crate::app::RowRawState::new(key.clone(), anchor));
        }
        let unresolved = matches!(
            self.browser.row_raw.as_ref().map(|s| &s.resolution),
            Some(crate::app::RowRawResolution::Unresolved)
        );
        if unresolved {
            if let Some(state) = &mut self.browser.row_raw {
                state.resolution = crate::app::RowRawResolution::Pending;
            }
            let tx = self.tx.clone();
            let ctx = self.egui_ctx.clone();
            // Clone only what the worker needs, only on the
            // expand that spawns it — never per frame.
            let job = match resolve {
                RowResolve::Item {
                    root,
                    root_is_mod,
                    item,
                } => RowResolveJob::Item {
                    root,
                    root_is_mod,
                    item: Box::new(item.clone()),
                },
                RowResolve::Lang {
                    root,
                    language,
                    key: lang_key,
                } => RowResolveJob::Lang {
                    root,
                    language,
                    key: lang_key.to_owned(),
                },
            };
            std::thread::spawn(move || {
                let containing = match &job {
                    RowResolveJob::Item {
                        root,
                        root_is_mod,
                        item,
                    } => modforge_core::row_anchor::resolve_item_file(root, *root_is_mod, item),
                    RowResolveJob::Lang {
                        root,
                        language,
                        key,
                    } => modforge_core::row_anchor::resolve_lang_file(root, *language, key),
                };
                let _ = tx.send(JobMsg::RowRawResolved(key, containing));
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
            });
        }
        // Clone the resolved entry out: actions/body need
        // &mut self, and the entry is small (shared Arcs).
        let resolution = match self.browser.row_raw.as_ref().map(|s| &s.resolution) {
            Some(crate::app::RowRawResolution::Found(entry)) => Ok(entry.clone()),
            Some(crate::app::RowRawResolution::Missing(msg)) => Err(msg.clone()),
            _ => {
                muted_small(ui, format!("Containing file: {containing}"));
                loading_placeholder(ui, 72.0);
                return;
            }
        };
        let entry = match resolution {
            Ok(entry) => entry,
            Err(msg) => {
                muted_small(ui, format!("Containing file: {containing}"));
                ui.label(egui::RichText::new(msg).color(WARNING).size(12.0));
                return;
            }
        };
        muted_small(ui, format!("Containing file: {}", entry.location()));
        if let Some(note) = stale_note {
            ui.label(egui::RichText::new(note).color(WARNING).size(12.0));
        }
        let action = self.file_actions_ui(
            ui,
            FilesTarget::Shared,
            &entry,
            RawActions::Full,
            typed_dirty,
        );
        self.handle_file_action(ui, FilesTarget::Shared, &entry, action.as_ref());
        self.raw_warnings_ui(ui, &entry, typed_dirty);
        self.row_anchor_note_ui(ui, &entry);
        let height = self.browser_list_height();
        self.raw_expanded_body_ui(ui, height, &entry, false);
    }

    /// Anchor status line above the raw body: row found
    /// (highlighted below), row missing from the document
    /// (changed since load, or a raw edit removed/renamed
    /// it — the typed section then shows the saved row and
    /// saving the raw edits removes it), or the document
    /// is not editable XML at all.
    fn row_anchor_note_ui(&mut self, ui: &mut egui::Ui, entry: &IndexedFile) {
        self.refresh_row_anchor_check(entry);
        let Some(state) = &self.browser.row_raw else {
            return;
        };
        let label = state.anchor.label();
        match state.check {
            Some(modforge_core::row_anchor::RowCheck::Present) => {
                if self.raw_dirty_for(entry) {
                    muted_small(
                        ui,
                        format!(
                            "Row {label} is in the raw edits below (highlighted); the typed \
                             section refreshes when the raw edits are saved in place."
                        ),
                    );
                } else {
                    muted_small(ui, format!("Row {label} highlighted below."));
                }
            }
            Some(modforge_core::row_anchor::RowCheck::Missing) => {
                ui.label(
                    egui::RichText::new(format!(
                        "Row {label} is not in this document — it changed since the row was \
                         loaded, or a raw edit removed/renamed it. The typed section still \
                         shows the saved row; saving these raw edits in place removes it."
                    ))
                    .color(WARNING)
                    .size(12.0),
                );
            }
            None => {
                if self
                    .files
                    .detail_entry
                    .as_ref()
                    .is_some_and(|d| d.same_location(entry))
                    && self.files.detail.is_some()
                {
                    muted_small(
                        ui,
                        "Containing file is not editable XML (too large or binary); \
                         clone/extract/save-as above still work.",
                    );
                }
            }
        }
    }

    /// Recompute the anchor check/path from the loaded raw
    /// document when they are stale (first load, or after
    /// a raw edit cleared them). One tree walk per edit,
    /// never per frame.
    fn refresh_row_anchor_check(&mut self, entry: &IndexedFile) {
        let stale = self.browser.row_raw.as_ref().is_some_and(|state| {
            state.check.is_none()
                && state
                    .entry()
                    .is_some_and(|resolved| resolved.same_location(entry))
        });
        if !stale {
            return;
        }
        if !self
            .files
            .detail_entry
            .as_ref()
            .is_some_and(|d| d.same_location(entry))
        {
            return;
        }
        let Some(xml) = self.files.detail.as_ref().and_then(|d| d.xml.as_ref()) else {
            return;
        };
        if let Some(state) = &mut self.browser.row_raw {
            state.check = Some(state.anchor.check_in(&xml.root));
            state.anchor_path = state.anchor.find_in(&xml.root);
        }
    }

    /// Typed-section warning for a row whose raw edits are
    /// unsaved: present = typed shows the saved version
    /// until the raw save refreshes it; missing = the raw
    /// edits remove/rename the row (parse-level error for
    /// the typed section, raw edits preserved).
    pub(crate) fn row_raw_typed_warning(&self, key: &crate::app::RowRawKey) -> Option<String> {
        let state = self.browser.row_raw.as_ref().filter(|s| &s.key == key)?;
        let entry = state.entry()?;
        if !self.raw_dirty_for(entry) {
            return None;
        }
        Some(match state.check {
            Some(modforge_core::row_anchor::RowCheck::Missing) => format!(
                "Unsaved raw edits remove or rename row {} — the typed section shows the \
                 saved row; saving the raw edits in place removes it.",
                state.anchor.label()
            ),
            _ => "Unsaved raw edits — this typed section shows the saved version; \
                  save the raw edits to refresh it."
                .to_owned(),
        })
    }

    /// Unsaved typed-editor edits for this row (item /
    /// STORM / localization editor): clone/extract would
    /// copy the saved containing file, and a raw save
    /// would be overwritten by the editor save/export, so
    /// both guard on it like the file kinds do.
    pub(crate) fn row_typed_dirty(&self, key: &crate::app::RowRawKey) -> bool {
        use crate::app::RowRawKey;
        match key {
            RowRawKey::Item {
                class, id, path, ..
            } => {
                let matches = |item: &modforge_core::model::ModItem| {
                    item.entry.class == class && &item.id == id && item.path.to_string() == *path
                };
                self.item_editor
                    .as_ref()
                    .is_some_and(|e| e.dirty && matches(&e.item))
                    || self
                        .storm_editor
                        .as_ref()
                        .is_some_and(|e| e.dirty && matches(&e.item))
            }
            RowRawKey::Lang { language, key, .. } => self.lang_editor.as_ref().is_some_and(|e| {
                e.dirty
                    && e.language == *language
                    && e.entries.iter().any(|entry| &entry.key == key)
            }),
        }
    }

    /// Root + stale note for a row raw section: base game
    /// Data / game dir, or the source mod's folder. A mod
    /// with unexported edits may differ from its files on
    /// disk — the raw section shows the saved file and
    /// says so instead of silently copying stale content.
    pub(super) fn row_raw_root(
        &self,
        source: Option<usize>,
        lang: bool,
    ) -> Option<(PathBuf, bool, Option<String>)> {
        let forge = self.forge.as_ref()?;
        let game_dir = &forge.user_config.game_dir;
        if game_dir.trim().is_empty() {
            return None;
        }
        if let Some(index) = source {
            let m = forge.mods.get(index)?;
            let stale = self.unexported.contains_key(&m.id).then(|| {
                format!(
                    "Mod {} has unexported edits — the raw section shows the file on \
                     disk; export the mod to sync it.",
                    m.id
                )
            });
            Some((m.folder_in(game_dir), true, stale))
        } else {
            let root = if lang {
                PathBuf::from(game_dir)
            } else {
                modforge_core::paths::data_dir(game_dir)
            };
            Some((root, false, None))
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
            // Row kinds: the dirty detail is this kind's
            // containing file (resolved for its row).
            BrowserKind::Items | BrowserKind::Storm | BrowserKind::Localization => {
                self.browser.row_raw.as_ref().is_some_and(|state| {
                    state.key.kind() == kind
                        && state
                            .entry()
                            .is_some_and(|entry| entry.same_location(detail))
                })
            }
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
            || self.row_editor_dirty_for(entry)
    }

    /// Unsaved item/STORM/localization editor edits for a
    /// row in this containing file: a raw save would be
    /// overwritten by the editor save/export (or overwrite
    /// it), so raw save refuses until one side is saved.
    fn row_editor_dirty_for(&self, entry: &IndexedFile) -> bool {
        let Some(state) = &self.browser.row_raw else {
            return false;
        };
        state
            .entry()
            .is_some_and(|resolved| resolved.same_location(entry))
            && self.row_typed_dirty(&state.key)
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
        let location = entry.location();
        truncated_label(
            ui,
            &location,
            ui.available_width(),
            egui::FontId::proportional(14.0),
            ACCENT,
        )
        .on_hover_text(location);
        let meta = format!(
            "{} · {} · {}{}",
            entry.kind().label(),
            modforge_core::util::human_bytes(entry.size),
            entry.inner,
            if entry.loose.is_some() {
                " · loose file"
            } else {
                " · inside a pak"
            }
        );
        truncated_label(
            ui,
            &meta,
            ui.available_width(),
            egui::FontId::proportional(12.0),
            MUTED,
        )
        .on_hover_text(meta);
        if let Some(detail) = &self.files_state(target).detail {
            warning_line(ui, "Novel shapes", &detail.novel);
            if let Some(xml) = &detail.xml {
                warning_line(ui, "Edited save will drop/move", &xml.lossy);
            }
        }
        let is_dds = modforge_core::files::is_split_dds_member(&entry.inner);
        if textures && modforge_core::files::is_texture_file(&entry.inner) {
            self.texture_preview_ui(ui, target, entry);
        } else if self.browser.kind == BrowserKind::Files
            && !self.delta_detail_ui(ui, target, entry)
            && !self.skald_detail_ui(ui, target, entry)
            && !self.movie_detail_ui(ui, target, entry)
        {
            self.typed_preview_ui(ui, target, entry);
        }
        if self.browser.kind == BrowserKind::Files {
            self.xsd_form_ui(ui, target, entry);
        }
        let action = self.file_actions_ui(ui, target, entry, RawActions::Full, false);
        self.handle_file_action(ui, target, entry, action.as_ref());
        if textures && modforge_core::files::is_texture_file(&entry.inner) {
            self.texture_replace_ui(ui, target, entry);
            self.texture_used_by_ui(ui, entry);
        }
        let kind = self.browser.kind;
        let raw_dirty = self.files_state(target).dirty()
            && self
                .files_state(target)
                .detail_entry
                .as_ref()
                .is_some_and(|d| d.same_location(entry));
        if self.raw_header_ui(ui, kind, raw_dirty) {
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

    /// XSD-derived editor form in Files detail: explicit
    /// load click discovers a schema (declared
    /// noNamespaceSchemaLocation, else stem match) in the
    /// loaded index / game folder on a worker — nothing
    /// autoloads — then declared elements render as typed
    /// fields (enum combo, boolean checkbox, numeric/text
    /// with live enum/range/type problems, required-missing
    /// named with an Add button). Edits touch exactly one
    /// attribute in the same DOM the Raw Form|Text section
    /// serializes, so unknown attributes/elements and
    /// trivia survive; unknown attrs show as preserved.
    fn xsd_form_ui(&mut self, ui: &mut egui::Ui, target: FilesTarget, entry: &IndexedFile) {
        let has_xml = self
            .files_state(target)
            .detail
            .as_ref()
            .is_some_and(|d| d.xml.is_some() && !d.show_raw);
        if !has_xml {
            return;
        }
        let location = entry.location();
        let (title, load_label, hint) = (
            self.t("ui_xsd_form"),
            self.t("ui_xsd_form_load"),
            self.t("ui_xsd_form_hint"),
        );
        let state_matches = self
            .browser
            .xsd_form
            .as_ref()
            .is_some_and(|s| s.location == location);
        if !state_matches {
            ui.horizontal(|ui| {
                if ui.button(load_label).on_hover_text(hint).clicked() {
                    self.load_xsd_schema(target, entry);
                }
            });
            return;
        }
        let Some(state) = &self.browser.xsd_form else {
            return;
        };
        if state.pending {
            muted_small(ui, format!("{title}: loading schema…"));
            return;
        }
        if let Some(error) = &state.error {
            ui.label(
                egui::RichText::new(format!("{title}: {error}"))
                    .color(WARNING)
                    .size(12.0),
            );
            if ui.button(load_label).clicked() {
                self.load_xsd_schema(target, entry);
            }
            return;
        }
        let Some(schema) = state.schema.clone() else {
            return;
        };
        let schema_name = state.schema_name.clone();
        let Some(mut detail) = self.files_state_mut(target).detail.take() else {
            return;
        };
        let mut edits: Vec<(Vec<usize>, String, Option<String>)> = Vec::new();
        if let Some(xml) = &detail.xml {
            let (rows, total) = modforge_core::xsd::form_rows(&schema, &xml.root, 50);
            ui.label(
                egui::RichText::new(format!("{title} — {schema_name}"))
                    .strong()
                    .color(ACCENT),
            );
            muted_small(
                ui,
                format!(
                    "{total} schema-declared row(s){}",
                    if total > rows.len() {
                        format!(" (showing {})", rows.len())
                    } else {
                        String::new()
                    }
                ),
            );
            if rows.is_empty() {
                muted_small(
                    ui,
                    "This schema declares no element present in the document; the Raw Form tree | Text below still edits everything.",
                );
            }
            for row in &rows {
                egui::CollapsingHeader::new(&row.label)
                    .id_salt(("xsd_row", &location, &row.path))
                    .default_open(rows.len() <= 3)
                    .show(ui, |ui| {
                        for field in &row.fields {
                            xsd_field_ui(ui, &location, row, field, &mut edits);
                        }
                        for (name, value) in &row.unknown_attrs {
                            muted_small(
                                ui,
                                format!("{name}=\"{value}\" (not in schema — preserved)"),
                            );
                        }
                    });
            }
        }
        let mut changed = false;
        if let Some(xml) = &mut detail.xml {
            for (path, attr, value) in &edits {
                changed |= modforge_core::xsd::apply_form_edit(
                    &mut xml.root,
                    path,
                    attr,
                    value.as_deref(),
                );
            }
        }
        if changed && let Some(xml) = &detail.xml {
            let text = xml.serialize();
            detail.dirty = detail
                .saved_text
                .as_ref()
                .is_some_and(|saved| text != *saved);
            detail.preview = FilePreview::Text {
                text: truncate_chars(&text, TEXT_PREVIEW_CHARS),
                truncated: text.chars().count() > TEXT_PREVIEW_CHARS,
            };
            detail.novel = xml.novel_shapes();
        }
        self.files_state_mut(target).detail = Some(detail);
    }

    /// Discover + read the schema for this document on a
    /// worker: candidates from the already-loaded index
    /// (`.xsd` entries) plus game-folder discovery;
    /// declared location wins, else stem match.
    fn load_xsd_schema(&mut self, target: FilesTarget, entry: &IndexedFile) {
        let location = entry.location();
        let Some(root) = self
            .files_state(target)
            .detail
            .as_ref()
            .and_then(|d| d.xml.as_ref())
            .map(|xml| xml.root.clone())
        else {
            return;
        };
        let candidates: Vec<IndexedFile> = self
            .files_state(target)
            .entries
            .iter()
            .filter(|candidate| {
                modforge_core::util::ends_with_ignore_case(&candidate.inner, ".xsd")
            })
            .cloned()
            .collect();
        let inner = entry.inner.clone();
        let game_dir = self.settings.game_dir.trim().to_owned();
        self.browser.xsd_form = Some(crate::app::XsdFormState {
            location: location.clone(),
            schema_name: String::new(),
            schema: None,
            error: None,
            pending: true,
        });
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            use modforge_core::xsd::{
                discover_schemas, parse_xsd, read_schema, schema_for_document,
            };
            let result = (|| -> Result<(String, modforge_core::xsd::XsdSchema), String> {
                let mut available: Vec<String> =
                    candidates.iter().map(|c| c.inner.clone()).collect();
                let discovered = if game_dir.is_empty() {
                    Vec::new()
                } else {
                    discover_schemas(std::path::Path::new(&game_dir))
                };
                available.extend(discovered.iter().cloned());
                let chosen = schema_for_document(&root, &inner, &available).ok_or_else(|| {
                    format!(
                        "no schema discovered for {inner} ({} candidate(s) in index/game folder)",
                        available.len()
                    )
                })?;
                // Index candidate first (already-loaded
                // source wins), else game-folder schema.
                if let Some(candidate) = candidates.iter().find(|c| c.inner == chosen) {
                    let bytes = read_indexed(candidate).map_err(|e| e.to_string())?;
                    let schema = parse_xsd(&bytes, &chosen).map_err(|e| e.to_string())?;
                    return Ok((chosen, schema));
                }
                let schema = read_schema(std::path::Path::new(&game_dir), &chosen)
                    .map_err(|e| e.to_string())?;
                Ok((chosen, schema))
            })();
            let _ = tx.send(JobMsg::XsdSchemaLoaded(location, result));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    /// Typed preview in the Files detail: what the file
    /// is, without leaving Files. Real typed editing
    /// stays in the kind editor (Open in … editor above)
    /// — one editor owner per kind, no second dirty path.
    /// Summaries derive from the loaded detail each frame,
    /// so raw XML edits update them live.
    fn typed_preview_ui(&mut self, ui: &mut egui::Ui, target: FilesTarget, entry: &IndexedFile) {
        let Some(kind) = super::browser::editor_kind_for(&entry.inner, &entry.source) else {
            return;
        };
        match kind {
            BrowserKind::Textures if modforge_core::files::is_texture_file(&entry.inner) => {
                self.texture_preview_ui(ui, target, entry);
            }
            BrowserKind::Audio if modforge_core::audio::is_playable_audio(&entry.inner) => {
                let audio = modforge_core::audio::CollectedAudio {
                    inner: entry.inner.clone(),
                    source: entry.source.to_string(),
                    pak: entry.pak.as_deref().cloned(),
                    loose: entry.loose.clone(),
                    size: entry.size,
                    localization: false,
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
                                entry.kind().label(),
                                self.t(kind.title_key())
                            ),
                        );
                    }
                }
            }
        }
    }

    /// Typed Prefab / `.cdf` detail in Files: the delta
    /// over the generic XML tree below — named objects /
    /// attachments, safe field edits in place in the same
    /// DOM (same dirty/save/clone path, unknown shapes
    /// untouched), and clickable model/material/texture
    /// references. The raw section keeps the Form tree |
    /// Text toggle for everything else. Returns false when
    /// the loaded detail is not a scene document (or has
    /// not landed yet and the name does not claim to be
    /// one), so the caller falls back to the typed preview.
    /// Typed summary delta in Files detail: Prefab/`.cdf`
    /// scenes plus the generic-registry families where the
    /// raw tree is painful (BehaviorTrees, level Objects,
    /// unregistered database tables, Mannequin companions).
    /// Rows edit whitelisted present attributes in place in
    /// the same DOM the Raw section serializes.
    fn delta_detail_ui(
        &mut self,
        ui: &mut egui::Ui,
        target: FilesTarget,
        entry: &IndexedFile,
    ) -> bool {
        use modforge_core::formats::{
            scene_row_mut, scene_summary, typed_summary, SceneKind, TypedKind,
        };
        // A .cdf is a scene by extension even before the
        // detail lands; a prefab is one only by root tag
        // (its .xml name says nothing), so it waits for the
        // parse instead of guessing.
        let cdf_by_name = modforge_core::util::ends_with_ignore_case(&entry.inner, ".cdf");
        let is_scene = self
            .files_state(target)
            .detail
            .as_ref()
            .and_then(|d| d.xml.as_ref())
            .is_some_and(|xml| {
                SceneKind::of_root(&xml.root).is_some() || TypedKind::of_root(&xml.root).is_some()
            });
        if !is_scene {
            if cdf_by_name && self.files_state(target).detail.is_none() {
                muted_small(ui, "Loading preview…");
                return true;
            }
            return false;
        }
        let titles = (
            self.t("ui_scene_prefab"),
            self.t("ui_scene_cdf"),
            self.t("ui_typed_behaviortrees"),
            self.t("ui_typed_objects"),
            self.t("ui_typed_database"),
            self.t("ui_typed_mannequin"),
        );
        let (hint, text_mode_note) = (self.t("ui_scene_hint"), self.t("ui_scene_text_mode"));
        // Take the detail out so field edits can borrow the
        // DOM mutably while rows render; it goes back
        // before any self call (goto) runs.
        let Some(mut detail) = self.files_state_mut(target).detail.take() else {
            return true;
        };
        let mut clicked_ref: Option<modforge_core::formats::SceneRef> = None;
        let mut changed = false;
        // Normalize scene/typed summaries to one shape so
        // row rendering, field edits and ref clicks are a
        // single code path.
        struct Delta {
            heading: String,
            title: String,
            root_fields: Vec<modforge_core::formats::SceneField>,
            counts: Vec<(String, usize)>,
            rows: Vec<modforge_core::formats::SceneRow>,
            total_rows: usize,
            warnings: Vec<String>,
        }
        let delta = detail.xml.as_ref().and_then(|xml| {
            if let Some(summary) = scene_summary(&xml.root, 100) {
                Some(Delta {
                    heading: match summary.kind {
                        SceneKind::Prefab => titles.0.clone(),
                        SceneKind::CharacterDefinition => titles.1.clone(),
                    },
                    title: summary.title,
                    root_fields: summary.root_fields,
                    counts: summary.counts,
                    rows: summary.rows,
                    total_rows: summary.total_rows,
                    warnings: summary.warnings,
                })
            } else {
                typed_summary(&xml.root, 100).map(|summary| Delta {
                    heading: match summary.kind {
                        TypedKind::BehaviorTrees => titles.2.clone(),
                        TypedKind::LevelObjects => titles.3.clone(),
                        TypedKind::DatabaseTable => titles.4.clone(),
                        TypedKind::MannequinCompanion => titles.5.clone(),
                    },
                    title: summary.title,
                    root_fields: summary.root_fields,
                    counts: summary.counts,
                    rows: summary.rows,
                    total_rows: summary.total_rows,
                    warnings: summary.warnings,
                })
            }
        });
        if let Some(xml) = &mut detail.xml
            && let Some(summary) = delta
        {
            ui.label(egui::RichText::new(&summary.heading).strong().color(ACCENT));
            muted_small(
                ui,
                format!(
                    "{} · {}",
                    summary.title,
                    summary
                        .counts
                        .iter()
                        .map(|(label, count)| format!("{count} {label}"))
                        .collect::<Vec<_>>()
                        .join(" · ")
                ),
            );
            warning_line(ui, &summary.title, &summary.warnings);
            muted_small(ui, hint);
            // Text mode below owns the document while its
            // buffer exists (xml holds the last valid
            // parse): typed fields pause so the two never
            // race, refs and summary stay live.
            let text_mode = detail.text.is_some();
            if text_mode {
                ui.label(
                    egui::RichText::new(text_mode_note)
                        .color(WARNING)
                        .size(12.0),
                );
            }
            if !text_mode {
                for field in &summary.root_fields {
                    changed |= scene_field_ui(ui, &mut xml.root, field);
                }
            }
            for row in &summary.rows {
                let header = if row.detail.is_empty() {
                    row.label.clone()
                } else {
                    format!("{} — {}", row.label, row.detail)
                };
                egui::CollapsingHeader::new(header)
                    .id_salt(("delta_row", &entry.inner, &row.path))
                    .default_open(row.label == "Model")
                    .show(ui, |ui| {
                        if !text_mode && let Some(node) = scene_row_mut(&mut xml.root, &row.path) {
                            for field in &row.fields {
                                changed |= scene_field_ui(ui, node, field);
                            }
                        }
                        if !row.child_sections.is_empty() {
                            muted_small(
                                ui,
                                row.child_sections
                                    .iter()
                                    .map(|(tag, count)| {
                                        if *count > 0 {
                                            format!("<{tag}> ({count})")
                                        } else {
                                            format!("<{tag}>")
                                        }
                                    })
                                    .collect::<Vec<_>>()
                                    .join(" · "),
                            );
                        }
                        for reference in &row.refs {
                            if related_row(
                                ui,
                                reference.kind.label(),
                                &reference.value,
                                &format!("<{} {}>", reference.element, reference.attr),
                            ) {
                                clicked_ref = Some(reference.clone());
                            }
                        }
                    });
            }
            if summary.total_rows > summary.rows.len() {
                muted_small(
                    ui,
                    self.tf(
                        "ui_scene_more",
                        &[&(summary.total_rows - summary.rows.len()).to_string()],
                    ),
                );
            }
        }
        if changed && let Some(xml) = &detail.xml {
            let text = xml.serialize();
            detail.dirty = detail
                .saved_text
                .as_ref()
                .is_some_and(|saved| text != *saved);
            detail.preview = FilePreview::Text {
                text: truncate_chars(&text, TEXT_PREVIEW_CHARS),
                truncated: text.chars().count() > TEXT_PREVIEW_CHARS,
            };
            detail.novel = xml.novel_shapes();
        }
        self.files_state_mut(target).detail = Some(detail);
        if let Some(reference) = clicked_ref {
            self.goto_scene_ref(&reference);
        }
        true
    }

    /// Skald quest/dialog graph (read-only MVP): nodes are
    /// entries plus identified `Nodes`/`Elements`/`Dialogue`
    /// descendants, edges only where a reference attribute
    /// names another node in the same entry — unknown
    /// shapes show entry nodes, never fabricated edges.
    /// Pan/zoom/search/select with a detail panel; safe
    /// identity field edits land in the same DOM the Raw
    /// Form/Text section serializes. No structural graph
    /// editing. View state lives in egui memory keyed by
    /// file, so layout is stable across frames and nothing
    /// autoloads (the detail parse already happened on the
    /// file worker).
    fn skald_detail_ui(
        &mut self,
        ui: &mut egui::Ui,
        target: FilesTarget,
        entry: &IndexedFile,
    ) -> bool {
        use modforge_core::formats::{scene_row_mut, skald_graph, SceneField};
        let is_skald = self
            .files_state(target)
            .detail
            .as_ref()
            .and_then(|d| d.xml.as_ref())
            .is_some_and(|xml| skald_graph(&xml.root, 1).is_some());
        if !is_skald {
            return false;
        }
        let (title, hint, search_hint, text_mode_note) = (
            self.t("ui_skald_graph"),
            self.t("ui_skald_hint"),
            self.t("ui_skald_search"),
            self.t("ui_scene_text_mode"),
        );
        #[derive(Clone, Default)]
        struct GraphView {
            pan: egui::Vec2,
            zoom: f32,
            search: String,
            selected: Option<Vec<usize>>,
        }
        let view_id = egui::Id::unique(("skald_graph", &entry.inner));
        let mut view: GraphView = ui.data_mut(|data| data.get_temp(view_id).unwrap_or_default());
        if view.zoom <= 0.0 {
            view.zoom = 1.0;
        }
        let Some(mut detail) = self.files_state_mut(target).detail.take() else {
            return true;
        };
        let mut changed = false;
        if let Some(xml) = &mut detail.xml
            && let Some(graph) = skald_graph(&xml.root, 400)
        {
            ui.label(egui::RichText::new(&title).strong().color(ACCENT));
            muted_small(
                ui,
                format!(
                    "{} node(s) · {} edge(s)",
                    graph.total_nodes,
                    graph.edges.len()
                ),
            );
            warning_line(ui, "Skald", &graph.warnings);
            muted_small(ui, hint);
            let text_mode = detail.text.is_some();
            if text_mode {
                ui.label(
                    egui::RichText::new(text_mode_note)
                        .color(WARNING)
                        .size(12.0),
                );
            }
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut view.search)
                        .hint_text(&search_hint)
                        .desired_width(220.0),
                );
                if ui.button("−").clicked() {
                    view.zoom = (view.zoom / 1.25).clamp(0.2, 3.0);
                }
                if ui.button("+").clicked() {
                    view.zoom = (view.zoom * 1.25).clamp(0.2, 3.0);
                }
                if ui.button("Reset view").clicked() {
                    view.pan = egui::Vec2::ZERO;
                    view.zoom = 1.0;
                }
            });
            // Search matches select (and reveal in the
            // detail panel); the canvas highlight follows.
            let query = view.search.trim().to_lowercase();
            if !query.is_empty() {
                let mut shown = 0;
                for node in &graph.nodes {
                    if shown >= 20 {
                        break;
                    }
                    if node.label.to_lowercase().contains(&query)
                        || node.kind.to_lowercase().contains(&query)
                    {
                        shown += 1;
                        let selected = view.selected.as_ref() == Some(&node.path);
                        if ui
                            .selectable_label(
                                selected,
                                format!("{} — {} · {}", node.label, node.kind, node.section),
                            )
                            .clicked()
                        {
                            view.selected = Some(node.path.clone());
                        }
                    }
                }
            }
            let node_size = egui::vec2(170.0, 26.0);
            let pos_of = |node: &modforge_core::formats::SkaldGraphNode| {
                egui::pos2(
                    16.0 + node.layer as f32 * 210.0,
                    16.0 + node.row as f32 * 36.0,
                )
            };
            let (rect, response) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), 300.0),
                egui::Sense::click_and_drag(),
            );
            if response.dragged() {
                view.pan += response.drag_delta();
            }
            if response.hovered() {
                let (scroll, ctrl) = ui.input(|input| {
                    (
                        input.smooth_scroll_delta.y,
                        input.modifiers.ctrl || input.modifiers.command,
                    )
                });
                if ctrl && scroll != 0.0 {
                    view.zoom = (view.zoom * (scroll * 0.001).exp()).clamp(0.2, 3.0);
                }
            }
            let to_screen = |pos: egui::Pos2| rect.min + view.pan + (pos.to_vec2() * view.zoom);
            if response.clicked()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                view.selected = graph
                    .nodes
                    .iter()
                    .rev()
                    .find(|node| {
                        egui::Rect::from_min_size(to_screen(pos_of(node)), node_size * view.zoom)
                            .contains(pointer)
                    })
                    .map(|node| node.path.clone());
            }
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
            for edge in &graph.edges {
                let (Some(from), Some(to)) = (graph.nodes.get(edge.from), graph.nodes.get(edge.to))
                else {
                    continue;
                };
                let start = to_screen(pos_of(from) + egui::vec2(node_size.x, node_size.y / 2.0));
                let end = to_screen(pos_of(to) + egui::vec2(0.0, node_size.y / 2.0));
                painter.line_segment([start, end], egui::Stroke::new(1.0_f32, MUTED));
                painter.circle_filled(end, 2.5, MUTED);
            }
            for node in &graph.nodes {
                let node_rect =
                    egui::Rect::from_min_size(to_screen(pos_of(node)), node_size * view.zoom);
                if !rect.intersects(node_rect) {
                    continue;
                }
                let selected = view.selected.as_ref() == Some(&node.path);
                let matched = !query.is_empty() && node.label.to_lowercase().contains(&query);
                let fill = if selected {
                    ACCENT
                } else if node.layer == 0 {
                    ui.visuals().widgets.active.bg_fill
                } else {
                    ui.visuals().widgets.inactive.bg_fill
                };
                painter.rect_filled(node_rect, 4.0, fill);
                if matched && !selected {
                    painter.rect_stroke(
                        node_rect,
                        4.0,
                        egui::Stroke::new(1.5_f32, WARNING),
                        egui::StrokeKind::Inside,
                    );
                }
                let text_color = if selected {
                    egui::Color32::WHITE
                } else {
                    ui.visuals().text_color()
                };
                painter.text(
                    node_rect.min + egui::vec2(6.0, node_rect.height() / 2.0),
                    egui::Align2::LEFT_CENTER,
                    format!("{} · {}", node.label, node.kind),
                    egui::FontId::proportional(12.0 * view.zoom.clamp(0.6, 1.4)),
                    text_color,
                );
            }
            if graph.total_nodes > graph.nodes.len() {
                muted_small(
                    ui,
                    self.tf(
                        "ui_scene_more",
                        &[&(graph.total_nodes - graph.nodes.len()).to_string()],
                    ),
                );
            }
            // Detail panel: identity fields editable in
            // place (present attributes only), everything
            // else read-only here and editable in Raw below.
            if let Some(path) = view.selected.clone()
                && let Some(node) = graph.nodes.iter().find(|node| node.path == path)
            {
                ui.separator();
                ui.label(
                    egui::RichText::new(format!(
                        "{} — {} · {}",
                        node.label, node.kind, node.section
                    ))
                    .strong(),
                );
                if let Some(element) = scene_row_mut(&mut xml.root, &path) {
                    if !text_mode {
                        for attr in ["name", "Name", "id", "Id", "guid", "Guid"] {
                            if let Some(value) = element.attr(attr) {
                                let field = SceneField {
                                    attr: attr.to_owned(),
                                    value: value.to_owned(),
                                    numeric: false,
                                };
                                changed |= scene_field_ui(ui, element, &field);
                            }
                        }
                    }
                    let attrs: Vec<String> = element
                        .attrs
                        .iter()
                        .map(|(name, value)| format!("{name}={value}"))
                        .collect();
                    if !attrs.is_empty() {
                        muted_small(ui, attrs.join(" · "));
                    }
                    if !element.children.is_empty() {
                        muted_small(
                            ui,
                            element
                                .children
                                .iter()
                                .map(|child| {
                                    if child.children.is_empty() {
                                        format!("<{}>", child.tag)
                                    } else {
                                        format!("<{}> ({})", child.tag, child.children.len())
                                    }
                                })
                                .collect::<Vec<_>>()
                                .join(" · "),
                        );
                    }
                }
            }
        }
        ui.data_mut(|data| data.insert_temp(view_id, view));
        if changed && let Some(xml) = &detail.xml {
            let text = xml.serialize();
            detail.dirty = detail
                .saved_text
                .as_ref()
                .is_some_and(|saved| text != *saved);
            detail.preview = FilePreview::Text {
                text: truncate_chars(&text, TEXT_PREVIEW_CHARS),
                truncated: text.chars().count() > TEXT_PREVIEW_CHARS,
            };
            detail.novel = xml.novel_shapes();
        }
        self.files_state_mut(target).detail = Some(detail);
        true
    }

    /// Scene reference click → goto, same targets as item
    /// relations (material/texture kinds, Files for models
    /// and everything else), from the current source, and
    /// relations never load: an unloaded kind lands on its
    /// Load button with the search preset.
    fn goto_scene_ref(&mut self, reference: &modforge_core::formats::SceneRef) {
        use crate::app::{GotoIdentity, LoadPolicy};
        use modforge_core::formats::SceneRefKind;
        let basename = reference
            .value
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&reference.value)
            .to_owned();
        let (kind, identity) = match reference.kind {
            SceneRefKind::Material => (
                BrowserKind::Materials,
                GotoIdentity::InnerContains(basename),
            ),
            SceneRefKind::Texture => {
                let stem = [".dds", ".tiff", ".tif"]
                    .into_iter()
                    .find_map(|ext| {
                        basename
                            .get(..basename.len().saturating_sub(ext.len()))
                            .filter(|_| {
                                basename
                                    .get(basename.len().saturating_sub(ext.len())..)
                                    .is_some_and(|tail| tail.eq_ignore_ascii_case(ext))
                            })
                    })
                    .unwrap_or(&basename)
                    .to_owned();
                (BrowserKind::Textures, GotoIdentity::InnerContains(stem))
            }
            SceneRefKind::Model | SceneRefKind::File => (
                BrowserKind::Files,
                GotoIdentity::InnerSuffix(reference.value.replace('\\', "/")),
            ),
        };
        let source = self.current_source();
        self.goto(kind, identity, source, LoadPolicy::Never);
    }

    /// Read-only `.gfx` / `.bk2` header metadata in the
    /// Files detail: format/version, stage or dimensions,
    /// frame rate/count/duration, audio tracks, and named
    /// header problems. Nothing is decoded; the hex dump
    /// stays in the raw section below. Returns false for
    /// non-movie files.
    fn movie_detail_ui(&self, ui: &mut egui::Ui, target: FilesTarget, entry: &IndexedFile) -> bool {
        if !modforge_core::movie::is_movie_file(&entry.inner) {
            return false;
        }
        let Some(detail) = &self.files_state(target).detail else {
            muted_small(ui, "Loading preview…");
            return true;
        };
        let Some(movie) = &detail.movie else {
            // Detail landed without metadata (unreadable
            // file): the raw section's note says why.
            return true;
        };
        ui.label(
            egui::RichText::new(self.t(match movie.kind {
                modforge_core::movie::MovieKind::Gfx => "ui_movie_gfx",
                modforge_core::movie::MovieKind::Bk2 => "ui_movie_bk2",
            }))
            .strong()
            .color(ACCENT),
        );
        for line in &movie.lines {
            muted_small(ui, line.clone());
        }
        let problems_title = self.t("ui_movie_problems");
        warning_line(ui, &problems_title, &movie.problems);
        true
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
            if let Some(kind) = super::browser::editor_kind_for(&entry.inner, &entry.source)
                && kind != self.browser.kind
                && ui
                    .button(format!("Open in {} editor", self.t(kind.title_key())))
                    .clicked()
            {
                action = Some(FileAction::OpenEditor);
            }
            if self.browser.kind != BrowserKind::Files
                && ui
                    .button("Show in Files")
                    .on_hover_text("Open this file in the Files kind, same source")
                    .clicked()
            {
                action = Some(FileAction::ShowInFiles);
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
            // Model export: Files kind only, model files
            // only (.cgfm/.skina companions never get a
            // standalone export button; .cdf characters
            // export their CA_SKIN parts).
            if self.browser.kind == BrowserKind::Files
                && modforge_core::model_export::model_kind(&entry.inner).is_some()
            {
                ui.separator();
                let character = modforge_core::model_export::model_kind(&entry.inner)
                    == Some(modforge_core::model_export::ModelKind::Character);
                let export_label = self.t("ui_export_glb");
                let export_hover = if character {
                    self.t("ui_export_character_hover")
                } else {
                    self.t("ui_export_glb_hover")
                };
                if ui
                    .button(export_label)
                    .on_hover_text(export_hover)
                    .clicked()
                {
                    action = Some(FileAction::ExportGlb);
                }
                let blender_label = self.t("ui_open_in_blender");
                let blender_hover = if character {
                    self.t("ui_open_character_blender_hover")
                } else {
                    self.t("ui_open_in_blender_hover")
                };
                if ui
                    .button(blender_label)
                    .on_hover_text(blender_hover)
                    .clicked()
                {
                    action = Some(FileAction::OpenBlender);
                }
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
            Some(FileAction::OpenEditor) => self.open_in_editor(entry),
            Some(FileAction::ShowInFiles) => {
                let source = self.current_source();
                self.show_in_files(&entry.inner, source);
            }
            Some(FileAction::Save) => self.save_file_xml_entry(target, entry),
            Some(FileAction::SaveAs) => self.save_file_xml_as_entry(target, entry),
            Some(FileAction::CopyXml) => {
                if let Some(error) = self.raw_text_error(target, entry) {
                    self.error(error);
                    return;
                }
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
            Some(FileAction::ExportGlb) => self.export_model_entry(target, entry, false),
            Some(FileAction::OpenBlender) => self.export_model_entry(target, entry, true),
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
        // Raw body flows in the detail pane scroll.
        ui.set_width(ui.available_width());
        self.file_detail_body(ui, target, entry);
    }

    fn file_detail_body(&mut self, ui: &mut egui::Ui, target: FilesTarget, entry: &IndexedFile) {
        // Form (XML tree) | Text toggle for XML files: the
        // same pattern as every typed editor. Text mode
        // edits the whole file as XML text with live
        // validation; leaving is blocked while invalid.
        let (form_label, text_label) = (self.t("ui_edit_form"), self.t("ui_edit_text"));
        let has_xml = self
            .files_state(target)
            .detail
            .as_ref()
            .is_some_and(|d| d.xml.is_some());
        if has_xml {
            let text_mode = self
                .files_state(target)
                .detail
                .as_ref()
                .is_some_and(|d| d.show_raw);
            if let Some(to_text) = form_text_toggle(ui, text_mode, &form_label, &text_label) {
                if to_text {
                    if let Some(detail) = &mut self.files_state_mut(target).detail
                        && let Some(xml) = &detail.xml
                    {
                        detail.text = Some(TextBuffer::new(xml.serialize()));
                        detail.show_raw = true;
                    }
                } else if let Some(error) = self.raw_text_error(target, entry) {
                    self.error(error);
                } else if let Some(detail) = &mut self.files_state_mut(target).detail {
                    detail.show_raw = false;
                    detail.text = None;
                }
            }
        }
        // Row anchor for this file, when a row kind's raw
        // section resolved it: highlight + scroll to the
        // row element. Taken out as clones so the detail
        // borrow below stays disjoint.
        self.refresh_row_anchor_check(entry);
        let (anchor, anchor_path, mut scroll_pending) = match &self.browser.row_raw {
            Some(state)
                if state
                    .entry()
                    .is_some_and(|resolved| resolved.same_location(entry)) =>
            {
                (
                    Some(state.anchor.clone()),
                    state.anchor_path.clone(),
                    state.scroll_pending,
                )
            }
            _ => (None, None, false),
        };
        let state = self.files_state_mut(target);
        let Some(detail) = &mut state.detail else {
            return;
        };
        if detail.show_raw && detail.text.is_some() {
            let text_changed = detail
                .text
                .as_mut()
                .is_some_and(|buffer| text_buffer_ui(ui, buffer, ("raw_text", &entry.inner), 36));
            if text_changed {
                let text = detail
                    .text
                    .as_ref()
                    .map(|b| b.text.clone())
                    .unwrap_or_default();
                match GenericXml::parse_str_detailed(&text) {
                    Ok(xml) => {
                        if let Some(buffer) = &mut detail.text {
                            buffer.error = None;
                            buffer.warnings.clone_from(&xml.lossy);
                        }
                        detail.novel = xml.novel_shapes();
                        detail.preview = FilePreview::Text {
                            text: truncate_chars(&text, TEXT_PREVIEW_CHARS),
                            truncated: text.chars().count() > TEXT_PREVIEW_CHARS,
                        };
                        let serialized = xml.serialize();
                        detail.dirty = detail
                            .saved_text
                            .as_ref()
                            .is_some_and(|saved| serialized != *saved);
                        detail.xml = Some(xml);
                    }
                    Err(e) => {
                        if let Some(buffer) = &mut detail.text {
                            buffer.error = Some(e.to_string());
                            buffer.warnings.clear();
                        }
                        detail.dirty = true;
                    }
                }
                // Anchor re-check against the last valid
                // document, like a tree edit.
                let edited_check = match (&anchor, &detail.xml) {
                    (Some(anchor), Some(xml)) => {
                        Some((anchor.check_in(&xml.root), anchor.find_in(&xml.root)))
                    }
                    _ => None,
                };
                if let Some(row_state) = &mut self.browser.row_raw
                    && row_state
                        .entry()
                        .is_some_and(|resolved| resolved.same_location(entry))
                {
                    row_state.scroll_pending = scroll_pending;
                    if let Some((check, path)) = edited_check {
                        row_state.check = Some(check);
                        row_state.anchor_path = path;
                    }
                }
            }
            return;
        }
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
                &mut XmlAnchor {
                    path: anchor_path.as_deref(),
                    scroll_pending: &mut scroll_pending,
                },
            );
            state.drafts = drafts;
            let edited_check = if changed {
                let text = xml.serialize();
                detail.dirty = detail
                    .saved_text
                    .as_ref()
                    .is_some_and(|saved| text != *saved);
                detail.preview = FilePreview::Text {
                    text: truncate_chars(&text, TEXT_PREVIEW_CHARS),
                    truncated: text.chars().count() > TEXT_PREVIEW_CHARS,
                };
                anchor
                    .as_ref()
                    .map(|anchor| (anchor.check_in(&xml.root), anchor.find_in(&xml.root)))
            } else {
                None
            };
            // Write the scroll flag back, and re-check the
            // anchor against the edited document (one walk
            // per edit): a raw edit that removes/renames
            // the row flips the typed warning to missing.
            if let Some(row_state) = &mut self.browser.row_raw
                && row_state
                    .entry()
                    .is_some_and(|resolved| resolved.same_location(entry))
            {
                row_state.scroll_pending = scroll_pending;
                if let Some((check, path)) = edited_check {
                    row_state.check = Some(check);
                    row_state.anchor_path = path;
                }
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
    /// decoded image (split set assembled) over a
    /// checkerboard (alpha reads as transparency, not
    /// black), channel R/G/B/A view, mip selector,
    /// zoom/pan, format/set-diagnosis note, convert-to-PNG.
    /// Decode happens once per selected location on a
    /// worker and is cached (failures included; the one
    /// preview is the bounded cache — channel/mip switches
    /// re-upload from its pixels, never re-decode);
    /// selecting is the deliberate trigger, like the
    /// hex/text preview. Controls and the viewport are
    /// always allocated at fixed height, so loading /
    /// error / channel states never shift the layout.
    fn texture_preview_ui(&mut self, ui: &mut egui::Ui, target: FilesTarget, entry: &IndexedFile) {
        use modforge_core::tex::codec::ChannelView;
        const VIEWPORT_H: f32 = 320.0;
        self.ensure_texture_preview(target, entry);
        let pending = self
            .browser
            .texture_pending
            .as_deref()
            .is_some_and(|l| entry.location_eq(l));
        let has_preview = self
            .browser
            .texture_preview
            .as_ref()
            .is_some_and(|p| entry.location_eq(&p.location) && p.handle.is_some());
        // Re-upload the GPU texture when channel/mip/nearest
        // changed (pixels are already in RAM).
        if has_preview
            && let Some(preview) = &mut self.browser.texture_preview
            && preview.view_dirty
            && let Some(rgba) = preview.shown()
        {
            let pixels = preview.channel.apply(&rgba.pixels);
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [rgba.width as usize, rgba.height as usize],
                &pixels,
            );
            let options = if preview.nearest {
                egui::TextureOptions::NEAREST
            } else {
                egui::TextureOptions::LINEAR
            };
            preview.handle = Some(ui.ctx().load_texture(
                format!("browser-tex-{}", preview.location),
                image,
                options,
            ));
            preview.view_dirty = false;
        }
        // Compare texture re-uploads with the same
        // channel/mip/nearest as the preview.
        if let Some(compare) = &mut self.browser.texture_compare
            && entry.location_eq(&compare.location)
            && compare.view_dirty
            && let Some(preview) = &self.browser.texture_preview
            && let Some(rgba) = compare.shown(preview.mip)
        {
            let pixels = preview.channel.apply(&rgba.pixels);
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [rgba.width as usize, rgba.height as usize],
                &pixels,
            );
            let options = if preview.nearest {
                egui::TextureOptions::NEAREST
            } else {
                egui::TextureOptions::LINEAR
            };
            compare.handle = Some(ui.ctx().load_texture(
                format!("browser-tex-compare-{}", compare.location),
                image,
                options,
            ));
            compare.view_dirty = false;
        }
        let compare_active = self
            .browser
            .texture_compare
            .as_ref()
            .is_some_and(|c| entry.location_eq(&c.location) && c.handle.is_some());
        let compare_pending = self
            .browser
            .texture_compare_pending
            .as_deref()
            .is_some_and(|l| entry.location_eq(l));
        let (mut compare_mode, mut compare_slider, mut blink_other) =
            match &self.browser.texture_compare {
                Some(c) if entry.location_eq(&c.location) => (c.mode, c.slider, c.blink_other),
                _ => (crate::app::CompareMode::SideBySide, 0.5, false),
            };
        let (mut channel, mut mip, mip_count, mut zoom, mut pan, note) =
            match &self.browser.texture_preview {
                Some(preview) if entry.location_eq(&preview.location) => (
                    preview.channel,
                    preview.mip,
                    preview.mips.len(),
                    preview.zoom,
                    preview.pan,
                    Some(preview.note.clone()),
                ),
                _ => (ChannelView::Rgba, 0, 0, None, egui::Vec2::ZERO, None),
            };
        let mut save_format: Option<modforge_core::tex::convert::ImageFormat> = None;
        let mut compare_clicked = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(self.t("ui_tex_channel"));
            for view in ChannelView::ALL {
                if ui
                    .add_enabled(
                        has_preview,
                        egui::Button::selectable(channel == view, view.label()),
                    )
                    .clicked()
                {
                    channel = view;
                }
            }
            ui.separator();
            ui.label(self.t("ui_tex_mip"));
            let mut mip_value = mip as i64;
            if ui
                .add_enabled(
                    has_preview && mip_count > 1,
                    egui::DragValue::new(&mut mip_value)
                        .range(0..=mip_count.saturating_sub(1) as i64),
                )
                .changed()
            {
                mip = mip_value.max(0) as usize;
            }
            ui.label(format!("/ {}", mip_count.saturating_sub(1)));
            ui.separator();
            ui.label(self.t("ui_tex_zoom"));
            if ui
                .add_enabled(
                    has_preview,
                    egui::Button::selectable(zoom.is_none(), self.t("ui_tex_fit")),
                )
                .clicked()
            {
                zoom = None;
                pan = egui::Vec2::ZERO;
            }
            if ui
                .add_enabled(has_preview, egui::Button::new("100%"))
                .clicked()
            {
                zoom = Some(1.0);
            }
            let fit_percent = self
                .browser
                .texture_preview
                .as_ref()
                .and_then(|p| p.shown())
                .map_or(100.0, |rgba| {
                    ((ui.available_width() / rgba.width.max(1) as f32)
                        .min(VIEWPORT_H / rgba.height.max(1) as f32)
                        .min(4.0))
                        * 100.0
                });
            let mut percent = zoom.map_or(fit_percent, |z| z * 100.0);
            if ui
                .add_enabled(
                    has_preview,
                    egui::DragValue::new(&mut percent)
                        .range(5.0..=1600.0)
                        .suffix("%")
                        .speed(1.0),
                )
                .changed()
            {
                zoom = Some((percent / 100.0).clamp(0.05, 16.0));
            }
            ui.separator();
            for (format, label) in [
                (modforge_core::tex::convert::ImageFormat::Png, "Save as PNG…"),
                (modforge_core::tex::convert::ImageFormat::Tga, "TGA…"),
                (
                    modforge_core::tex::convert::ImageFormat::Tiff,
                    "TIFF…",
                ),
            ] {
                if ui
                    .add_enabled(has_preview, egui::Button::new(label))
                    .on_hover_text(
                        "Convert the assembled set (gloss merged into alpha; TIFF keeps normal float packing)",
                    )
                    .clicked()
                {
                    save_format = Some(format);
                }
            }
            ui.separator();
            if ui
                .add_enabled(
                    has_preview && self.busy.is_none(),
                    egui::Button::selectable(
                        compare_active || compare_pending,
                        self.t("ui_tex_compare"),
                    ),
                )
                .on_hover_text(
                    "Compare with the other source's version (mod vs vanilla; deliberate click collects its index)",
                )
                .clicked()
            {
                compare_clicked = true;
            }
            for (mode, key) in [
                (crate::app::CompareMode::SideBySide, "ui_tex_compare_side"),
                (crate::app::CompareMode::Blink, "ui_tex_compare_blink"),
                (crate::app::CompareMode::Slider, "ui_tex_compare_slider"),
            ] {
                if ui
                    .add_enabled(
                        compare_active,
                        egui::Button::selectable(compare_mode == mode, self.t(key)),
                    )
                    .clicked()
                {
                    compare_mode = mode;
                }
            }
            if ui
                .add_enabled(
                    compare_active && compare_mode == crate::app::CompareMode::Blink,
                    egui::Button::selectable(blink_other, self.t("ui_tex_compare_other")),
                )
                .clicked()
            {
                blink_other = !blink_other;
            }
        });
        // Fixed-height viewport: checkerboard + image,
        // drag to pan, scroll to zoom.
        let width = ui.available_width();
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, VIEWPORT_H), egui::Sense::click_and_drag());
        if pending {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Loading preview…",
                egui::FontId::proportional(13.0),
                MUTED,
            );
        } else if has_preview
            && let Some(preview) = &self.browser.texture_preview
            && let (Some(handle), Some(rgba)) = (&preview.handle, preview.shown())
        {
            let tex_size = egui::vec2(rgba.width.max(1) as f32, rgba.height.max(1) as f32);
            let fit = (rect.width() / tex_size.x)
                .min(rect.height() / tex_size.y)
                .min(4.0);
            let scale = zoom.unwrap_or(fit);
            if response.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if scroll != 0.0 {
                    zoom = Some((scale * (1.0 + scroll * 0.001)).clamp(0.05, 16.0));
                }
            }
            let compare = self
                .browser
                .texture_compare
                .as_ref()
                .filter(|c| entry.location_eq(&c.location))
                .and_then(|c| c.handle.as_ref().zip(c.shown(mip)).map(|(h, r)| (c, h, r)));
            if response.dragged() {
                if compare.is_some() && compare_mode == crate::app::CompareMode::Slider {
                    if let Some(pos) = response.interact_pointer_pos() {
                        compare_slider =
                            ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
                    }
                } else {
                    pan += response.drag_delta();
                }
            }
            // Keep some of the image inside the viewport.
            let img_size = tex_size * scale;
            let limit = (img_size + rect.size()) / 2.0;
            pan.x = pan.x.clamp(-limit.x, limit.x);
            pan.y = pan.y.clamp(-limit.y, limit.y);
            match compare {
                Some((compare_state, other_handle, other_rgba)) => {
                    let other_size = egui::vec2(
                        other_rgba.width.max(1) as f32,
                        other_rgba.height.max(1) as f32,
                    );
                    match compare_mode {
                        crate::app::CompareMode::SideBySide => {
                            let half = egui::vec2(rect.width() / 2.0, rect.height());
                            let left = egui::Rect::from_min_size(rect.min, half);
                            let right =
                                egui::Rect::from_min_size(rect.min + egui::vec2(half.x, 0.0), half);
                            let fit_in = |r: egui::Rect, size: egui::Vec2| {
                                (r.width() / size.x).min(r.height() / size.y).min(4.0)
                            };
                            draw_texture_in_rect(
                                ui,
                                left,
                                left.center(),
                                handle,
                                tex_size,
                                zoom.unwrap_or_else(|| fit_in(left, tex_size)),
                                pan,
                            );
                            draw_texture_in_rect(
                                ui,
                                right,
                                right.center(),
                                other_handle,
                                other_size,
                                zoom.unwrap_or_else(|| fit_in(right, other_size)),
                                pan,
                            );
                            let painter = ui.painter_at(rect);
                            painter.line_segment(
                                [rect.center_top(), rect.center_bottom()],
                                egui::Stroke::new(1.0, MUTED),
                            );
                            painter.text(
                                left.left_top() + egui::vec2(6.0, 4.0),
                                egui::Align2::LEFT_TOP,
                                "This",
                                egui::FontId::proportional(12.0),
                                ACCENT,
                            );
                            painter.text(
                                right.left_top() + egui::vec2(6.0, 4.0),
                                egui::Align2::LEFT_TOP,
                                &compare_state.other_label,
                                egui::FontId::proportional(12.0),
                                ACCENT,
                            );
                        }
                        crate::app::CompareMode::Blink => {
                            if blink_other {
                                draw_texture_in_rect(
                                    ui,
                                    rect,
                                    rect.center(),
                                    other_handle,
                                    other_size,
                                    scale,
                                    pan,
                                );
                            } else {
                                draw_texture_in_rect(
                                    ui,
                                    rect,
                                    rect.center(),
                                    handle,
                                    tex_size,
                                    scale,
                                    pan,
                                );
                            }
                        }
                        crate::app::CompareMode::Slider => {
                            draw_texture_in_rect(
                                ui,
                                rect,
                                rect.center(),
                                handle,
                                tex_size,
                                scale,
                                pan,
                            );
                            let divider = rect.left() + compare_slider * rect.width();
                            let clip = egui::Rect::from_min_max(
                                rect.min,
                                egui::pos2(divider, rect.bottom()),
                            );
                            draw_texture_in_rect(
                                ui,
                                clip,
                                rect.center(),
                                other_handle,
                                other_size,
                                scale,
                                pan,
                            );
                            ui.painter_at(rect).line_segment(
                                [
                                    egui::pos2(divider, rect.top()),
                                    egui::pos2(divider, rect.bottom()),
                                ],
                                egui::Stroke::new(2.0, ACCENT),
                            );
                        }
                    }
                }
                None => draw_texture_in_rect(ui, rect, rect.center(), handle, tex_size, scale, pan),
            }
            if response.hovered() {
                response.on_hover_text("Drag to pan · scroll to zoom");
            }
        } else {
            ui.painter()
                .rect_filled(rect, 4.0, egui::Color32::from_gray(40));
        }
        if let Some(note) = note {
            muted_small(ui, note);
        } else {
            // Reserve the note line so the sections below
            // do not jump when the decode lands.
            muted_small(ui, " ");
        }
        if compare_active
            && let Some(compare) = &self.browser.texture_compare
            && entry.location_eq(&compare.location)
        {
            let delta = compare.other_total as i64 - compare.current_total as i64;
            muted_small(
                ui,
                format!(
                    "Compare {}: {} · set size {} vs this {} ({}{})",
                    compare.other_label,
                    compare.note,
                    modforge_core::util::human_bytes(compare.other_total),
                    modforge_core::util::human_bytes(compare.current_total),
                    if delta >= 0 { "+" } else { "−" },
                    modforge_core::util::human_bytes(delta.unsigned_abs()),
                ),
            );
        } else if compare_pending {
            muted_small(ui, "Collecting the other source for compare…");
        }
        // Write view state back; a channel/mip change (or
        // crossing into pixel-zoom) re-uploads next frame.
        if let Some(preview) = &mut self.browser.texture_preview
            && entry.location_eq(&preview.location)
        {
            let nearest = zoom.is_some_and(|z| z >= 2.0);
            if preview.channel != channel || preview.mip != mip || preview.nearest != nearest {
                preview.view_dirty = true;
            }
            preview.channel = channel;
            preview.mip = mip.min(preview.mips.len().saturating_sub(1));
            preview.zoom = zoom;
            preview.pan = pan;
            preview.nearest = nearest;
            if preview.view_dirty
                && let Some(compare) = &mut self.browser.texture_compare
                && entry.location_eq(&compare.location)
            {
                compare.view_dirty = true;
            }
        }
        if let Some(compare) = &mut self.browser.texture_compare
            && entry.location_eq(&compare.location)
        {
            compare.mode = compare_mode;
            compare.slider = compare_slider;
            compare.blink_other = blink_other;
        }
        if compare_clicked {
            self.texture_compare_toggle(target, entry);
        }
        if let Some(format) = save_format {
            self.save_texture_as(target, entry, format);
        }
    }

    /// Compare toggle: decode the other source's version
    /// of this texture (mod ↔ vanilla; base-game textures
    /// compare against the Clone-into-mod destination).
    /// The click is the deliberate load: the other index is
    /// collected on a worker and cached, or reused from the
    /// Files kind / a previous compare. Nothing autoloads.
    fn texture_compare_toggle(&mut self, target: FilesTarget, entry: &IndexedFile) {
        if self
            .browser
            .texture_compare
            .as_ref()
            .is_some_and(|c| entry.location_eq(&c.location))
            || self
                .browser
                .texture_compare_pending
                .as_deref()
                .is_some_and(|l| entry.location_eq(l))
        {
            self.browser.texture_compare = None;
            self.browser.texture_compare_pending = None;
            return;
        }
        let loaded_source = self
            .files_state(target)
            .loaded_source
            .clone()
            .unwrap_or_else(|| {
                self.browser.kinds[BrowserKind::Textures]
                    .list
                    .pointed
                    .clone()
            });
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let game_dir = forge.user_config.game_dir.clone();
        let (other_source, other_root, other_label) = match &loaded_source {
            PageSource::Mod(_) | PageSource::Custom(_) => (
                PageSource::BaseGame,
                modforge_core::paths::data_dir(&game_dir),
                "vanilla (base game)".to_owned(),
            ),
            PageSource::BaseGame => {
                let Some(mod_index) = self.files_state(target).clone_mod else {
                    self.error(
                        "Choose a destination mod in Clone into mod to compare against it."
                            .to_owned(),
                    );
                    return;
                };
                let Some(m) = forge.mods.get(mod_index) else {
                    self.error("Destination mod no longer exists.".to_owned());
                    return;
                };
                (
                    PageSource::Mod(mod_index),
                    mod_folder(&game_dir, &m.id),
                    format!("mod {}", m.id),
                )
            }
        };
        if game_dir.trim().is_empty() {
            self.warn("No game directory configured (Settings).".to_owned());
            return;
        }
        let base_inner = modforge_core::tex::set::part_kind(&entry.inner)
            .map_or_else(|| entry.inner.clone(), |(base, _)| base.to_owned());
        let current_total: u64 = clone_set(&self.files_state(target).entries, entry)
            .iter()
            .map(|member| member.size)
            .sum();
        let location = entry.location();
        // Reuse an already-loaded index for the other source
        // (Files kind, or the cached compare index) instead
        // of re-walking its paks.
        let cached_entries: Option<std::sync::Arc<Vec<IndexedFile>>> =
            if self.files.loaded_source.as_ref() == Some(&other_source) {
                Some(std::sync::Arc::new(self.files.entries.clone()))
            } else if self
                .browser
                .texture_compare_index
                .as_ref()
                .is_some_and(|(source, _)| *source == other_source)
            {
                self.browser
                    .texture_compare_index
                    .as_ref()
                    .map(|(_, entries)| std::sync::Arc::clone(entries))
            } else {
                None
            };
        self.browser.texture_compare_pending = Some(location.clone());
        let spawned = self.spawn_job("ui_loading", move |tx| {
            let (entries, cache) = if let Some(entries) = cached_entries {
                (entries, None)
            } else {
                let (entries, _skipped) = collect_file_index(&other_root);
                let entries = std::sync::Arc::new(entries);
                let cache = Some((other_source, std::sync::Arc::clone(&entries)));
                (entries, cache)
            };
            let set = modforge_core::files::find_texture_set(&entries, &base_inner);
            let other_total: u64 = set.iter().map(|member| member.size).sum();
            let result = if set.is_empty() {
                Err(format!(
                    "No {base_inner} in {other_label} to compare against."
                ))
            } else {
                decode_texture_set(set)
            };
            let _ = tx.send(JobMsg::TextureCompareLoaded(
                location,
                other_label,
                current_total,
                other_total,
                result,
                cache,
            ));
        });
        if !spawned {
            self.browser.texture_compare_pending = None;
        }
    }

    /// Replace/import row (Textures kind): pick a
    /// PNG/TGA/TIFF/JPEG, encode on a worker with the
    /// profile (by destination suffix, manual override) and
    /// output shape (match existing set by default), then
    /// confirm a plan naming every write/overwrite/stale
    /// removal/backup. Loose mod/custom textures replace in
    /// place; pak entries and base-game textures are never
    /// written over — they clone-then-replace into the
    /// chosen mod (the Clone-into-mod selector above; a
    /// mod's own pak texture defaults to that mod, landing
    /// as a loose override in its Data).
    fn texture_replace_ui(&mut self, ui: &mut egui::Ui, target: FilesTarget, entry: &IndexedFile) {
        use modforge_core::tex::replace::SetShape;
        use modforge_core::tex::set::PartKind;
        let set = clone_set(&self.files_state(target).entries, entry);
        let existing_split = set.iter().any(|member| {
            matches!(
                modforge_core::tex::set::part_kind(&member.inner),
                Some((_, PartKind::Colour(_)))
            )
        });
        let base_inner = modforge_core::tex::set::part_kind(&entry.inner).map_or_else(
            || {
                // Raster .tif/.tiff: the DDS set takes its stem.
                let stem = entry
                    .inner
                    .rsplit_once('.')
                    .map_or(entry.inner.as_str(), |(stem, _)| stem);
                format!("{stem}.dds")
            },
            |(base, _)| base.to_owned(),
        );
        let loaded_source = self
            .files_state(target)
            .loaded_source
            .clone()
            .unwrap_or_else(|| {
                self.browser.kinds[BrowserKind::Textures]
                    .list
                    .pointed
                    .clone()
            });
        let in_place = entry.loose.is_some() && loaded_source != PageSource::BaseGame;
        let dest_mod = self
            .files_state(target)
            .clone_mod
            .or_else(|| loaded_source.mod_index());
        let (mut profile, mut shape, mut separate_gloss) = {
            let state = self.files_state(target);
            (state.tex_profile, state.tex_shape, state.tex_separate_gloss)
        };
        let mut replace_clicked = false;
        ui.horizontal_wrapped(|ui| {
            let auto = self.t("ui_tex_profile_auto");
            let selected = profile.map_or(auto.as_str(), |p| p.display_name());
            let profile_label = self.t("ui_tex_profile");
            combo_value(
                ui,
                "tex_replace_profile",
                &profile_label,
                selected,
                &mut profile,
                std::iter::once((None, auto.as_str())).chain(
                    modforge_core::image::FormatProfile::ALL
                        .into_iter()
                        .map(|p| (Some(p), p.display_name())),
                ),
            );
            let (match_label, split_label, combined_label) = (
                self.t("ui_tex_shape_match"),
                self.t("ui_tex_shape_split"),
                self.t("ui_tex_shape_combined"),
            );
            let shape_text = match shape {
                SetShape::MatchExisting => match_label.as_str(),
                SetShape::Split => split_label.as_str(),
                SetShape::Combined => combined_label.as_str(),
            };
            let shape_label = self.t("ui_tex_output_shape");
            combo_value(
                ui,
                "tex_replace_shape",
                &shape_label,
                shape_text,
                &mut shape,
                [
                    (SetShape::MatchExisting, match_label.as_str()),
                    (SetShape::Split, split_label.as_str()),
                    (SetShape::Combined, combined_label.as_str()),
                ],
            );
            ui.checkbox(&mut separate_gloss, self.t("ui_kcd_separate_gloss"));
            let button_label = self.t(if in_place {
                "ui_tex_replace"
            } else {
                "ui_tex_replace_into_mod"
            });
            let button = ui.add_enabled(
                self.busy.is_none() && (in_place || dest_mod.is_some()),
                egui::Button::new(button_label),
            );
            let button = if in_place {
                button.on_hover_text(
                    "Encode a PNG/TGA/TIFF/JPEG over this loose texture set (confirm names every file)",
                )
            } else if dest_mod.is_some() {
                button.on_hover_text(
                    "Pak/base-game texture: write the replacement as loose files into the chosen mod, never over the pak",
                )
            } else {
                button.on_hover_text("Choose a destination mod in Clone into mod first")
            };
            replace_clicked = button.clicked();
            if let Some((done, total)) = self.texture_job_progress {
                muted_small(ui, format!("{done}/{total}"));
            }
        });
        let state = self.files_state_mut(target);
        state.tex_profile = profile;
        state.tex_shape = shape;
        state.tex_separate_gloss = separate_gloss;
        if !replace_clicked {
            return;
        }
        if self.files_state(target).dirty() {
            self.error(
                "Unsaved raw edits in this list — save or discard them before replacing a texture."
                    .to_owned(),
            );
            return;
        }
        let Some(input) = rfd::FileDialog::new()
            .add_filter("Image", &["png", "tga", "tif", "tiff", "jpg", "jpeg"])
            .pick_file()
        else {
            return;
        };
        // Destination base + stale extras + reload decision.
        let (dest_base, extra_removals, reload_after) = if in_place {
            let loose = entry.loose.clone().expect("in_place means loose");
            let file_name = base_inner.rsplit('/').next().unwrap_or(&base_inner);
            let dest = loose
                .parent()
                .map_or_else(|| PathBuf::from(file_name), |dir| dir.join(file_name));
            let extra = if modforge_core::files::is_split_dds_member(&entry.inner) {
                Vec::new()
            } else {
                vec![loose]
            };
            (dest, extra, true)
        } else {
            let Some(mod_index) = dest_mod else {
                return;
            };
            let Some(forge) = self.forge.as_ref() else {
                return;
            };
            let Some(m) = forge.mods.get(mod_index) else {
                self.error("Destination mod no longer exists.".to_owned());
                return;
            };
            let base = modforge_core::paths::existing_child_ci(
                &mod_folder(&forge.user_config.game_dir, &m.id),
                "Data",
            );
            let dest = base.join(modforge_core::paths::canonical_inner_path(&base_inner));
            let reload = loaded_source == PageSource::Mod(mod_index);
            (dest, Vec::new(), reload)
        };
        let backup_dir = self
            .forge
            .as_ref()
            .map_or_else(modforge_core::paths::config_dir, |f| f.config_dir.clone())
            .join("Backups")
            .join("texture-replace")
            .join(
                dest_base
                    .file_stem()
                    .map_or_else(|| "texture".into(), |s| s.to_string_lossy().into_owned()),
            );
        self.spawn_job("ui_loading", move |tx| {
            let _ = tx.send(JobMsg::TextureJobProgress(0, 1));
            let result = modforge_core::tex::replace::plan_replace(
                &modforge_core::tex::replace::ReplaceRequest {
                    input,
                    dest_base,
                    existing_split,
                    shape,
                    profile,
                    separate_gloss,
                    backup_dir,
                    extra_removals,
                },
            )
            .map(Box::new)
            .map_err(|e| e.to_string());
            let _ = tx.send(JobMsg::TextureJobProgress(1, 1));
            let _ = tx.send(JobMsg::TextureReplacePlanned(result, reload_after));
        });
    }

    /// Key of the reverse texture-reference indexes for
    /// the current state (see `TextureRefsKey`).
    pub(crate) fn texture_refs_key(&self) -> TextureRefsKey {
        TextureRefsKey {
            items_generation: self.items_generation,
            textures_source: self.browser.kinds[BrowserKind::Textures]
                .list
                .pointed
                .clone(),
            materials_generation: self.materials.generation,
            materials_source: self.materials.loaded_source.clone(),
        }
    }

    /// Build the reverse texture-reference indexes if
    /// stale. Only already-loaded kinds are searched —
    /// building loads nothing: item pools are the pointed
    /// mod (when full-loaded) plus the base game (when
    /// game data is loaded), materials are whatever the
    /// Materials kind has loaded. Extraction scans those
    /// pools in parallel once per key; every later
    /// selection is a same-stem bucket lookup, never a
    /// rescan. Measured (sandbox, synthetic 30k rows all
    /// icon-bearing): extract+build ~12 ms, lookup
    /// ~0.4 µs (`texture_ref_*` benches) — inline build,
    /// no worker/placeholder needed. Scope labels record
    /// exactly what was (and was not) searched for the
    /// section's honest note.
    pub(crate) fn ensure_texture_refs(&mut self) {
        // Cache-hit check on borrowed fields: building the
        // key cloned both PageSources (a PathBuf for a
        // custom source) on every frame just to compare.
        if self.texture_refs_cache.as_ref().is_some_and(|cache| {
            cache.key.items_generation == self.items_generation
                && cache.key.textures_source
                    == self.browser.kinds[BrowserKind::Textures].list.pointed
                && cache.key.materials_generation == self.materials.generation
                && cache.key.materials_source == self.materials.loaded_source
        }) {
            return;
        }
        let key = self.texture_refs_key();
        let Some(forge) = &self.forge else {
            return;
        };
        let mut pools: Vec<(Option<usize>, &[modforge_core::model::ModItem])> = Vec::new();
        let mut searched: Vec<String> = Vec::new();
        let mut missing: Vec<String> = Vec::new();
        if let PageSource::Mod(index) = &key.textures_source {
            match forge.mods.get(*index) {
                Some(m) if !m.is_metadata() => {
                    searched.push(format!("mod {}", m.id));
                    pools.push((Some(*index), &m.items));
                }
                Some(m) => missing.push(format!("mod {} items not loaded", m.id)),
                None => missing.push("mod items not loaded".to_owned()),
            }
        }
        if forge.game_data_loaded {
            searched.push("base game".to_owned());
            pools.push((None, &forge.game.items));
        } else {
            missing.push("base game items not loaded".to_owned());
        }
        let mut item_rows = Vec::new();
        for (source, items) in pools {
            for (index, attr, ref_key) in
                modforge_core::texture_refs::extract_item_texture_refs(items)
            {
                item_rows.push((
                    ref_key,
                    ItemTextureRef {
                        source,
                        index,
                        attr,
                    },
                ));
            }
        }
        let materials_scope = key
            .materials_source
            .as_ref()
            .map(|source| self.source_label_for(source));
        let material_rows = if key.materials_source.is_some() {
            let files: Vec<&modforge_core::material::MaterialFile> = self
                .materials
                .entries
                .iter()
                .map(|entry| &entry.collected.file)
                .collect();
            modforge_core::texture_refs::extract_material_texture_refs(&files)
                .into_iter()
                .map(|(entry, material, map, ref_key)| {
                    (
                        ref_key,
                        MaterialTextureRef {
                            entry,
                            material,
                            map,
                        },
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        self.texture_refs_cache = Some(TextureRefsCache {
            key,
            items: modforge_core::texture_refs::TextureRefIndex::build(item_rows),
            materials: modforge_core::texture_refs::TextureRefIndex::build(material_rows),
            items_scope: (!searched.is_empty()).then(|| searched.join(" + ")),
            items_missing: missing.join("; "),
            materials_scope,
        });
    }

    /// "Used by" back-links in the Textures detail: item
    /// rows whose icon / `.dds` attribute references this
    /// texture, and loaded materials whose texture files
    /// reference it. Collapsed by default (expansion
    /// persists across selections, like Related); the
    /// header count is qualified whenever a kind in scope
    /// was not loaded, so zero never claims "unused"
    /// beyond the searched kinds. Rows jump through the
    /// goto funnel with `LoadPolicy::Never` — an unloaded
    /// target kind shows its Load button, nothing loads
    /// by itself. The Load buttons in the body are the
    /// deliberate way to widen the searched scope.
    fn texture_used_by_ui(&mut self, ui: &mut egui::Ui, entry: &IndexedFile) {
        /// Rows rendered per group; the header count stays
        /// exact and the remainder is named, never dropped
        /// silently (a default texture can have thousands
        /// of material referrers).
        const ROW_CAP: usize = 200;
        self.ensure_texture_refs();
        let Some(cache) = &self.texture_refs_cache else {
            return;
        };
        // Borrowed, capped rows + borrowed scope labels:
        // this runs per frame, and cloning every referrer
        // (material rows carry two Strings each) plus the
        // scope strings — even collapsed, for a header
        // count — was pure waste. Totals stay exact.
        let (item_total, item_refs) = cache.items.referrers_capped(&entry.inner, ROW_CAP);
        let (material_total, material_refs) =
            cache.materials.referrers_capped(&entry.inner, ROW_CAP);
        let items_scope = &cache.items_scope;
        let items_missing = &cache.items_missing;
        let materials_scope = &cache.materials_scope;
        let materials_source = &cache.key.materials_source;
        let textures_source = &cache.key.textures_source;
        let total = item_total + material_total;
        let complete = items_missing.is_empty() && materials_scope.is_some();
        let header = if complete {
            format!("Used by ({total})")
        } else {
            format!("Used by ({total} in loaded kinds)")
        };
        let mut jump_item: Option<ItemTextureRef> = None;
        let mut jump_material: Option<usize> = None;
        let mut load_items = false;
        let mut load_materials = false;
        ui.add_space(6.0);
        egui::CollapsingHeader::new(egui::RichText::new(header).strong().color(ACCENT))
            .id_salt("texture_used_by")
            .default_open(false)
            .show(ui, |ui| {
                ui.label(egui::RichText::new(format!("Items ({item_total})")).strong());
                match items_scope {
                    Some(scope) => {
                        let note = if items_missing.is_empty() {
                            format!("Searched loaded items: {scope}.")
                        } else {
                            format!("Searched loaded items: {scope} ({items_missing}).")
                        };
                        muted_small(ui, note);
                    }
                    None => {
                        muted_small(
                            ui,
                            format!(
                                "Items not searched ({items_missing}) — load Items to search them."
                            ),
                        );
                    }
                }
                if !items_missing.is_empty()
                    && ui
                        .button("Load items to search")
                        .on_hover_text(
                            "Load the item pools for this texture's source, then search them",
                        )
                        .clicked()
                {
                    load_items = true;
                }
                for referrer in &item_refs {
                    let Some(item) = self
                        .forge
                        .as_ref()
                        .and_then(|forge| match referrer.source {
                            Some(index) => forge.mods.get(index),
                            None => Some(&forge.game),
                        })
                        .and_then(|data| data.items.get(referrer.index))
                    else {
                        continue;
                    };
                    let source_label = match referrer.source {
                        Some(index) => self
                            .forge
                            .as_ref()
                            .and_then(|forge| forge.mods.get(index))
                            .map_or_else(|| format!("mod {index}"), |m| format!("mod {}", m.id)),
                        None => "base game".to_owned(),
                    };
                    let detail = format!("{} · {} · {source_label}", item.id, referrer.attr);
                    if related_row(ui, item.entry.class, &item.display_label(), &detail) {
                        jump_item = Some(**referrer);
                    }
                }
                if item_total > item_refs.len() {
                    muted_small(
                        ui,
                        format!(
                            "…and {} more item rows not shown.",
                            item_total - item_refs.len()
                        ),
                    );
                }

                ui.add_space(4.0);
                ui.label(egui::RichText::new(format!("Materials ({material_total})")).strong());
                if let Some(scope) = materials_scope {
                    let different = materials_source.as_ref() != Some(textures_source);
                    muted_small(
                        ui,
                        format!(
                            "Searched loaded materials: {scope}{}.",
                            if different {
                                " (different source than this texture)"
                            } else {
                                ""
                            }
                        ),
                    );
                } else {
                    muted_small(
                        ui,
                        "Materials not searched — the Materials kind is not loaded.",
                    );
                    if ui
                        .button("Load materials to search")
                        .on_hover_text("Load materials for this texture's source, then search them")
                        .clicked()
                    {
                        load_materials = true;
                    }
                }
                for referrer in &material_refs {
                    let Some(material) = self.materials.entries.get(referrer.entry) else {
                        continue;
                    };
                    let collected = &material.collected;
                    let label = collected
                        .inner
                        .rsplit('/')
                        .next()
                        .unwrap_or(&collected.inner);
                    let mut detail = format!(
                        "{} · {}",
                        referrer.map.as_deref().unwrap_or("Texture"),
                        collected.inner
                    );
                    if let Some(name) = &referrer.material {
                        detail = format!("{detail} · sub-material {name}");
                    }
                    if !collected.source.is_empty() {
                        detail = format!("{detail} · {}", collected.source);
                    }
                    if related_row(ui, "Material", label, &detail) {
                        jump_material = Some(referrer.entry);
                    }
                }
                if material_total > material_refs.len() {
                    muted_small(
                        ui,
                        format!(
                            "…and {} more materials not shown.",
                            material_total - material_refs.len()
                        ),
                    );
                }
            });
        // Owned sources only now, for the load/goto calls
        // below (the borrowed cache rows end with the
        // closure above).
        let textures_source = textures_source.clone();
        let materials_source = materials_source.clone();
        if load_items {
            let source = PageSource::from_mod_index(textures_source.mod_index());
            if !self.load_kind(BrowserKind::Items, &source) {
                self.load_game_data_async();
            }
        }
        if load_materials {
            self.load_kind(BrowserKind::Materials, &textures_source);
        }
        if let Some(referrer) = jump_item
            && let Some(item) = self
                .forge
                .as_ref()
                .and_then(|forge| match referrer.source {
                    Some(index) => forge.mods.get(index),
                    None => Some(&forge.game),
                })
                .and_then(|data| data.items.get(referrer.index))
                .cloned()
        {
            let kind = if item.entry.class == "Storm" {
                BrowserKind::Storm
            } else {
                BrowserKind::Items
            };
            self.goto(
                kind,
                crate::app::GotoIdentity::ItemRow {
                    class: item.entry.class.to_owned(),
                    id: item.id.clone(),
                    path: Some(item.path.to_string()),
                },
                PageSource::from_mod_index(referrer.source),
                crate::app::LoadPolicy::Never,
            );
        }
        if let Some(index) = jump_material
            && let Some(material) = self.materials.entries.get(index)
        {
            let identity = crate::app::GotoIdentity::FileRow {
                inner: material.collected.inner.clone(),
                origin: material.collected.source.clone(),
            };
            let source = materials_source.unwrap_or_else(|| textures_source.clone());
            self.goto(
                BrowserKind::Materials,
                identity,
                source,
                crate::app::LoadPolicy::Never,
            );
        }
    }

    /// Spawn thumbnail decodes for visible Textures rows
    /// (smallest mip, main part alone) on one worker;
    /// pending is capped so a fast scroll queues at most
    /// a screenful, and cached/pending rows never respawn.
    fn spawn_texture_thumbs(&mut self, wanted: Vec<IndexedFile>) {
        let mut batch: Vec<IndexedFile> = Vec::new();
        for entry in wanted {
            let location = entry.location();
            if self.browser.texture_thumbs.contains(&location)
                || self.browser.texture_thumb_pending.contains(&location)
            {
                continue;
            }
            if self.browser.texture_thumb_pending.len() >= 24 {
                break;
            }
            self.browser.texture_thumb_pending.insert(location);
            batch.push(entry);
        }
        if batch.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            for entry in &batch {
                let location = entry.location();
                let rgba = decode_thumbnail_entry(entry);
                if tx.send(JobMsg::TextureThumbLoaded(location, rgba)).is_err() {
                    break;
                }
            }
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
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

    /// Convert the selected texture to a PNG/TGA/TIFF file
    /// through the tex engine (assembled set, gloss merged
    /// into alpha, normal float packing for TIFF/PNG), so a
    /// pak texture exports exactly like the converter page.
    fn save_texture_as(
        &self,
        target: FilesTarget,
        entry: &IndexedFile,
        format: modforge_core::tex::convert::ImageFormat,
    ) {
        let stem = entry
            .inner
            .rsplit('/')
            .next()
            .unwrap_or("texture")
            .split(".dds")
            .next()
            .unwrap_or("texture")
            .split(".tif")
            .next()
            .unwrap_or("texture");
        let ext = format.extension();
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("{stem}.{ext}"))
            .add_filter(ext.to_ascii_uppercase(), &[ext])
            .save_file()
        else {
            return;
        };
        // Assemble + encode + write on a worker: a 4K texture
        // must not freeze the click frame.
        let set = clone_set(&self.files_state(target).entries, entry);
        let inner = entry.inner.clone();
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<String, String> {
                let bytes = export_texture_set(&set, &inner, format)?;
                std::fs::write(&path, bytes)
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
        source: &PageSource,
    ) {
        self.browser.kinds[kind].list.pending_source = Some(source.clone());
        if let Some((path, label)) = self.resolve_load_source(source) {
            self.load_files_from(target, kind, path, label);
        }
    }

    pub fn load_files_from(
        &mut self,
        target: FilesTarget,
        kind: BrowserKind,
        path: PathBuf,
        label: String,
    ) {
        let dirty = self.files_state(target).dirty();
        let discard_confirmed = self.discard_confirmed;
        {
            let list = &mut self.browser.kinds[kind].list;
            super::take_pending_source(
                &mut list.pending_source,
                &mut list.pointed,
                dirty,
                discard_confirmed,
            );
        };
        if dirty && !self.discard_confirmed {
            self.confirm_discard(crate::app::PendingDiscard::LoadFiles(
                path, label, target, kind,
            ));
            return;
        }
        // loaded_source is set when the result lands (payload
        // carries the source): marking it here stranded the
        // page loaded-but-empty when spawn was busy-refused.
        let source = self.browser.kinds[kind].list.pointed.clone();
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
    pub fn open_file(&mut self, target: FilesTarget, kind: BrowserKind, index: usize) {
        if self.files_state(target).dirty() && !self.discard_confirmed {
            let (source, inner) = self
                .files_state(target)
                .entries
                .get(index)
                .map(|entry| (entry.source.to_string(), entry.inner.clone()))
                .unwrap_or_default();
            self.confirm_discard(crate::app::PendingDiscard::OpenFile(
                index, target, kind, source, inner,
            ));
            return;
        }
        let Some(entry) = self.files_state(target).entries.get(index).cloned() else {
            return;
        };
        self.browser.kinds[kind].list.set_selection(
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

    /// Blocking raw text-mode parse error for this entry.
    fn raw_text_error(&self, target: FilesTarget, entry: &IndexedFile) -> Option<String> {
        let state = self.files_state(target);
        if !state
            .detail_entry
            .as_ref()
            .is_some_and(|d| d.same_location(entry))
        {
            return None;
        }
        state
            .detail
            .as_ref()
            .and_then(|d| d.text.as_ref())
            .and_then(|b| b.error.clone())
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
        if let Some(error) = self.raw_text_error(target, entry) {
            self.error(error);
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
        // Trivia documents write their exact bytes (layout,
        // comments, encoding preserved; no header injection
        // or blank-line stripping). Fallback documents keep
        // the canonical XML writer.
        let written = match detail.xml.as_ref() {
            Some(xml) if xml.preserves_trivia() => {
                modforge_core::util::write_atomic(&path, &xml.serialize_bytes())
            }
            _ => modforge_core::util::write_xml(&text, &path),
        };
        let saved = match written {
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
        match super::browser::editor_kind_for(&entry.inner, &entry.source) {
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
            Some(BrowserKind::Items | BrowserKind::Storm) => {
                self.refresh_item_pool_after_raw_save(entry);
            }
            Some(BrowserKind::Localization) => {
                self.refresh_lang_pool_after_raw_save(entry);
            }
            _ => {}
        }
    }

    /// Which pool (base game / mod index) a saved loose
    /// containing file belongs to: the resolved row's
    /// source when the save came from a row raw section,
    /// else inferred from the loose path (mod folder /
    /// game dir). Unknown (save-as elsewhere) means no
    /// pool refresh: the copy is just a copy.
    fn row_source_for_entry(&self, entry: &IndexedFile) -> RowPoolSource {
        if let Some(state) = &self.browser.row_raw
            && state
                .entry()
                .is_some_and(|resolved| resolved.same_location(entry))
        {
            return RowPoolSource::from_mod_index(state.key.source());
        }
        let Some(loose) = entry.loose.as_ref() else {
            return RowPoolSource::Unknown;
        };
        let Some(forge) = self.forge.as_ref() else {
            return RowPoolSource::Unknown;
        };
        let game_dir = &forge.user_config.game_dir;
        if game_dir.trim().is_empty() {
            return RowPoolSource::Unknown;
        }
        for (index, m) in forge.mods.iter().enumerate() {
            if loose.starts_with(m.folder_in(game_dir)) {
                return RowPoolSource::Mod(index);
            }
        }
        if loose.starts_with(game_dir) {
            RowPoolSource::BaseGame
        } else {
            RowPoolSource::Unknown
        }
    }

    /// Raw XML saved in place under a table/STORM file:
    /// re-parse that one file and replace its rows in the
    /// typed pool, so the typed section shows the saved
    /// version instead of silently overwriting it on the
    /// next typed save/export. The selected row is
    /// re-selected from the new rows; a row the raw edits
    /// removed clears the selection with a warning. A mod
    /// pool refresh marks the mod unexported (export
    /// regenerates the pak from the pool).
    fn refresh_item_pool_after_raw_save(&mut self, entry: &IndexedFile) {
        let source = match self.row_source_for_entry(entry) {
            RowPoolSource::BaseGame => None,
            RowPoolSource::Mod(index) => Some(index),
            RowPoolSource::Unknown => return,
        };
        let Ok(bytes) = read_indexed(entry) else {
            return;
        };
        // Preserve the pool's existing path spelling for
        // this file (pak:inner vs loose inner), so row
        // identity and export staging stay put.
        let source_path = self
            .source_items(source)
            .iter()
            .find(|item| item.path.inner().eq_ignore_ascii_case(&entry.inner))
            .map_or_else(|| entry.inner.clone(), |item| item.path.to_string());
        let mut rows = Vec::new();
        modforge_core::services::read_items_from_xml(&bytes, &source_path, &mut rows);
        // STORM ids are minted on parse; keep the selected
        // storm row's id so selection/history survive.
        let selected = match &self.browser.row_raw {
            Some(state) => match &state.key {
                crate::app::RowRawKey::Item {
                    kind,
                    class,
                    id,
                    path,
                    ..
                } => Some((*kind, class.clone(), id.clone(), path.clone())),
                crate::app::RowRawKey::Lang { .. } => None,
            },
            None => None,
        };
        if let Some((_, _, id, _)) = &selected
            && rows.len() == 1
            && rows[0].is_storm()
        {
            rows[0].id.clone_from(id);
        }
        // Pool refresh must not turn a metadata pool into
        // an authoritative partial one.
        if let Some(index) = source
            && !self.ensure_mod_loaded_sync(index)
        {
            return;
        }
        let reselected = selected.as_ref().and_then(|(_, class, id, _)| {
            rows.iter()
                .find(|row| row.entry.class == class && &row.id == id)
                .cloned()
        });
        let Some(forge) = &mut self.forge else {
            return;
        };
        let data = match source {
            Some(index) => match forge.mods.get_mut(index) {
                Some(data) => data,
                None => return,
            },
            None => &mut forge.game,
        };
        data.items
            .retain(|item| item.path.to_string() != source_path);
        data.items.extend(rows);
        if let Some(index) = source {
            self.mark_unexported(index);
        } else {
            self.invalidate_previews();
        }
        if let Some(state) = &mut self.browser.row_raw {
            state.check = None;
            state.anchor_path = None;
            state.scroll_pending = false;
        }
        if let Some((kind, _, id, _)) = selected {
            if let Some(row) = reselected {
                self.set_selected_item_for(kind, Some(row));
            } else {
                self.set_selected_item_for(kind, None);
                self.warn(format!(
                    "Row {id} is no longer in the saved file — selection cleared"
                ));
            }
        }
    }

    /// Raw XML saved in place under a localization file:
    /// merge its keys into the typed pool (other files'
    /// keys stay), refresh the selected value, and remove
    /// the selected key when the raw edits deleted it.
    fn refresh_lang_pool_after_raw_save(&mut self, entry: &IndexedFile) {
        let source = match self.row_source_for_entry(entry) {
            RowPoolSource::BaseGame => None,
            RowPoolSource::Mod(index) => Some(index),
            RowPoolSource::Unknown => return,
        };
        let Ok(bytes) = read_indexed(entry) else {
            return;
        };
        let parsed = modforge_core::localization::parse_table(&bytes);
        let (language, selected_key) = match &self.browser.row_raw {
            Some(state) => match &state.key {
                crate::app::RowRawKey::Lang { language, key, .. } => (*language, Some(key.clone())),
                crate::app::RowRawKey::Item { .. } => (self.lang_choice(), None),
            },
            None => (
                self.lang_choice(),
                self.lang_selected().map(|(key, _, _)| key.clone()),
            ),
        };
        if let Some(index) = source
            && !self.ensure_mod_loaded_sync(index)
        {
            return;
        }
        let selected_value = selected_key
            .as_ref()
            .and_then(|key| parsed.get(key).cloned());
        let Some(forge) = &mut self.forge else {
            return;
        };
        let data = match source {
            Some(index) => match forge.mods.get_mut(index) {
                Some(data) => data,
                None => return,
            },
            None => &mut forge.game,
        };
        let map = data.localizations.entry(language).or_default();
        for (key, value) in parsed {
            map.insert(key, value);
        }
        if let (Some(key), None) = (&selected_key, &selected_value) {
            map.shift_remove(key);
        }
        if let Some(index) = source {
            self.mark_unexported(index);
        } else {
            self.invalidate_previews();
        }
        if let Some(state) = &mut self.browser.row_raw {
            state.check = None;
            state.anchor_path = None;
            state.scroll_pending = false;
        }
        if let Some(key) = selected_key {
            if let Some(value) = selected_value {
                if let Some((selected, _, related)) = self.lang_selected().cloned()
                    && selected == key
                {
                    self.set_lang_selected(Some((key, value, related)));
                }
            } else {
                self.set_lang_selected(None);
                self.warn(format!(
                    "Key {key} is no longer in the saved file — selection cleared"
                ));
            }
        }
    }

    fn save_file_xml_as_entry(&mut self, target: FilesTarget, entry: &IndexedFile) {
        if let Some(error) = self.raw_text_error(target, entry) {
            self.error(error);
            return;
        }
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
            match detail.xml.as_ref() {
                Some(xml) if xml.preserves_trivia() => {
                    modforge_core::util::write_atomic(&path, &xml.serialize_bytes())
                }
                _ => modforge_core::util::write_xml(&text, &path),
            }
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
                let bytes = xml.serialize_bytes();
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
        if let Some(error) = self.raw_text_error(target, entry) {
            self.error(error);
            return;
        }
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
        self.write_or_confirm(PendingFileWrite {
            base,
            files,
            done_message: done,
        });
    }

    fn extract_file_entry(&mut self, target: FilesTarget, entry: &IndexedFile) {
        if let Some(error) = self.raw_text_error(target, entry) {
            self.error(error);
            return;
        }
        let Some((entry, files)) = self.entry_set_bytes(target, entry) else {
            return;
        };
        let Some(dir) = pick_folder() else {
            return;
        };
        let done = format!("Extracted {} to {}", entry.inner, dir.display());
        self.write_or_confirm(PendingFileWrite {
            base: dir,
            files,
            done_message: done,
        });
    }

    /// Browser Files Export GLB… / Open in Blender: pick the
    /// output (save dialog, or the config-dir model-exports
    /// cache for Blender), confirm overwrite, then run the
    /// core pipeline on a worker. Converter/Blender discovery
    /// happens first, so a missing tool errors before any
    /// dialog or job. Nothing loads: resolution uses the
    /// already-loaded Files index of this source.
    fn export_model_entry(&mut self, target: FilesTarget, entry: &IndexedFile, open_blender: bool) {
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let config_dir = forge.config_dir.clone();
        let stem = entry
            .inner
            .rsplit('/')
            .next()
            .unwrap_or(&entry.inner)
            .rsplit_once('.')
            .map_or(entry.inner.as_str(), |(stem, _)| stem)
            .to_owned();
        let output = if open_blender {
            config_dir.join("model-exports").join(format!("{stem}.glb"))
        } else {
            let Some(path) = rfd::FileDialog::new()
                .add_filter("GLB", &["glb"])
                .set_file_name(format!("{stem}.glb"))
                .save_file()
            else {
                return;
            };
            path
        };
        let pending = super::PendingModelExport {
            target,
            entry: entry.clone(),
            output: output.clone(),
            open_blender,
        };
        // The Blender cache file is ModForge's own; a user
        // file from the save dialog confirms first. A .cdf
        // character writes into the folder named by the
        // output stem, so that folder confirms instead.
        let character = modforge_core::model_export::model_kind(&entry.inner)
            == Some(modforge_core::model_export::ModelKind::Character);
        let confirm_path = if character {
            output.with_extension("")
        } else {
            output
        };
        if !open_blender && confirm_path.exists() {
            self.pending_model_export = Some(pending);
            self.confirm(
                "Overwrite existing file?".to_owned(),
                format!("{} already exists. Overwrite it?", confirm_path.display()),
                super::ConfirmAction::OverwriteGlb,
            );
            return;
        }
        self.start_model_export(pending, open_blender);
    }

    /// Finish the confirmed pending GLB export, if any.
    pub fn run_pending_model_export(&mut self) {
        if let Some(pending) = self.pending_model_export.take() {
            self.start_model_export(pending, true);
        }
    }

    fn start_model_export(&mut self, pending: super::PendingModelExport, overwrite: bool) {
        use modforge_core::model_export::{
            discover_tool, export_glb, ExportOptions, IndexedModelSource, ToolDiscovery, ToolKind,
        };
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let config_dir = forge.config_dir.clone();
        let converter = match discover_tool(
            ToolKind::Converter,
            &ToolDiscovery::for_app(&forge.user_config.converter_path, &config_dir),
        ) {
            Ok(found) => found,
            Err(e) => {
                self.error(e.to_string());
                return;
            }
        };
        let blender = if pending.open_blender {
            match discover_tool(
                ToolKind::Blender,
                &ToolDiscovery::for_app(&forge.user_config.blender_path, &config_dir),
            ) {
                Ok(found) => Some(found),
                Err(e) => {
                    self.error(e.to_string());
                    return;
                }
            }
        } else {
            None
        };
        // Relevant index slice for the worker: the model
        // folder (companions, folder .mtl), every .mtl
        // (embedded/MaterialRef targets), every texture
        // (material references) and every model/.cdf
        // (character parts and skeletons may live outside
        // the model folder) — not the whole ~1M index.
        let folder = modforge_core::model_export::folder_of(&pending.entry.inner).to_owned();
        let entries: Vec<IndexedFile> = self
            .files_state(pending.target)
            .entries
            .iter()
            .filter(|candidate| {
                modforge_core::model_export::folder_of(&candidate.inner)
                    .eq_ignore_ascii_case(&folder)
                    || modforge_core::util::ends_with_ignore_case(&candidate.inner, ".mtl")
                    || modforge_core::files::is_texture_file(&candidate.inner)
                    || [".png", ".tga", ".jpg", ".jpeg", ".bmp"].iter().any(|ext| {
                        modforge_core::util::ends_with_ignore_case(&candidate.inner, ext)
                    })
                    || modforge_core::model_export::model_kind(&candidate.inner).is_some()
                    || modforge_core::model_export::is_model_companion(&candidate.inner)
            })
            .cloned()
            .collect();
        let entry = pending.entry;
        let output = pending.output;
        self.spawn_job("ui_model_exporting", move |tx| {
            let result = (|| -> Result<Box<modforge_core::model_export::ExportReport>, String> {
                let model_bytes = read_indexed(&entry).map_err(|e| e.to_string())?;
                let source = IndexedModelSource::new(&entries);
                let options = ExportOptions {
                    overwrite,
                    ..ExportOptions::new(converter)
                };
                export_glb(&source, &entry.inner, Some(model_bytes), &output, &options)
                    .map(Box::new)
                    .map_err(|e| e.to_string())
            })();
            let _ = tx.send(JobMsg::ModelExportDone(result, blender));
        });
    }

    /// Model export landing: summary toast, every warning
    /// and missing texture named, then Blender launch when
    /// that was the action.
    pub fn on_model_export_done(
        &mut self,
        result: Result<Box<modforge_core::model_export::ExportReport>, String>,
        blender: Option<PathBuf>,
    ) {
        match result {
            Err(e) => self.error(e),
            Ok(report) => {
                for warning in &report.warnings {
                    self.warn(warning.clone());
                }
                if !report.missing_textures.is_empty() {
                    self.warn(format!(
                        "Textures not found in this source: {}",
                        report.missing_textures.join(", ")
                    ));
                }
                let material = match &report.material {
                    Some((inner, how)) => format!("material {inner} ({})", how.describe()),
                    None if report.parts.len() > 1 => {
                        format!("{} part(s)", report.parts.len())
                    }
                    None => "no material resolved".to_owned(),
                };
                let skeleton = match &report.skeleton {
                    Some((inner, how)) => {
                        format!(", skeleton {inner} ({})", how.describe())
                    }
                    None => String::new(),
                };
                self.success(format!(
                    "Exported {} to {} ({material}{skeleton}, {} file(s) staged, {} mesh(es))",
                    report.model_inner,
                    report.output.display(),
                    report.staged.len(),
                    report.glb.meshes
                ));
                if let Some(blender) = blender {
                    let opened = match &report.blender_script {
                        Some(script) => {
                            modforge_core::model_export::open_in_blender_script(&blender, script)
                        }
                        None => {
                            modforge_core::model_export::open_in_blender(&blender, &report.output)
                        }
                    };
                    match opened {
                        Ok(script) => self.success(format!(
                            "Opened in Blender (import script {})",
                            script.display()
                        )),
                        Err(e) => self.error(e.to_string()),
                    }
                }
            }
        }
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
        text: None,
        hex_only,
        movie: None,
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
        // Movies over the cap still get header metadata
        // from a 4 KiB prefix (a .bk2 is routinely bigger
        // than the preview cap); hex pages in below it.
        if modforge_core::movie::is_movie_file(&entry.inner) {
            return match read_indexed_prefix(entry, modforge_core::movie::MOVIE_HEADER_BYTES) {
                Ok(bytes) => {
                    let movie =
                        modforge_core::movie::movie_metadata(&entry.inner, &bytes, entry.size);
                    let shown = bytes.len().min(512);
                    FileDetail {
                        preview: FilePreview::Hex {
                            loaded: shown,
                            text: hex_dump(&bytes[..shown]),
                        },
                        xml: None,
                        novel: Vec::new(),
                        saved_text: None,
                        dirty: false,
                        show_raw: false,
                        text: None,
                        hex_only,
                        movie,
                    }
                }
                Err(e) => note(FilePreview::Note(format!("Cannot read: {e}"))),
            };
        }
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
                text: None,
                hex_only,
                movie: modforge_core::movie::movie_metadata(&entry.inner, &bytes, entry.size),
            }
        }
        Err(e) => note(FilePreview::Note(format!("Cannot read: {e}"))),
    }
}

/// Draw one texture centred in `rect` over a checkerboard
/// (alpha reads as transparency), clipped to `rect` — the
/// preview viewport and every compare mode share it.
fn draw_texture_in_rect(
    ui: &egui::Ui,
    rect: egui::Rect,
    center: egui::Pos2,
    handle: &egui::TextureHandle,
    tex_size: egui::Vec2,
    scale: f32,
    pan: egui::Vec2,
) {
    if !rect.is_positive() {
        return;
    }
    let img_size = tex_size * scale;
    let img_rect = egui::Rect::from_center_size(center + pan, img_size);
    let painter = ui.painter_at(rect);
    let visible = img_rect.intersect(rect);
    if visible.is_positive() {
        const CELL: f32 = 16.0;
        let light = egui::Color32::from_gray(96);
        let dark = egui::Color32::from_gray(64);
        painter.rect_filled(visible, 0.0, dark);
        let x0 = ((visible.left() - img_rect.left()) / CELL).floor() as i64;
        let x1 = ((visible.right() - img_rect.left()) / CELL).ceil() as i64;
        let y0 = ((visible.top() - img_rect.top()) / CELL).floor() as i64;
        let y1 = ((visible.bottom() - img_rect.top()) / CELL).ceil() as i64;
        for cy in y0..y1 {
            for cx in x0..x1 {
                if (cx + cy).rem_euclid(2) == 0 {
                    let cell = egui::Rect::from_min_size(
                        img_rect.min + egui::vec2(cx as f32 * CELL, cy as f32 * CELL),
                        egui::vec2(CELL, CELL),
                    )
                    .intersect(visible);
                    painter.rect_filled(cell, 0.0, light);
                }
            }
        }
    }
    painter.image(
        handle.id(),
        img_rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
}

/// Assemble a texture set's colour (and alpha companion)
/// DDS from its indexed parts. Alpha-only sets return the
/// companion as the colour. Raster textures error here —
/// they have no DDS to assemble.
fn assemble_texture_dds(
    set: &[IndexedFile],
) -> Result<(modforge_core::tex::Dds, Option<modforge_core::tex::Dds>), String> {
    use modforge_core::tex::set::{part_kind, PartKind};
    let mut color_main = None;
    let mut alpha_main = None;
    let mut color_chunks: Vec<(u32, &IndexedFile)> = Vec::new();
    let mut alpha_chunks: Vec<(u32, &IndexedFile)> = Vec::new();
    for member in set {
        match part_kind(&member.inner) {
            Some((_, PartKind::Main)) => color_main = Some(member),
            Some((_, PartKind::AlphaMain)) => alpha_main = Some(member),
            Some((_, PartKind::Colour(n))) => color_chunks.push((n, member)),
            Some((_, PartKind::Alpha(n))) => alpha_chunks.push((n, member)),
            _ => {}
        }
    }
    let assemble = |main: &IndexedFile,
                    chunks: &mut Vec<(u32, &IndexedFile)>,
                    trimmed: bool|
     -> Result<modforge_core::tex::Dds, String> {
        chunks.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
        let main_bytes = read_indexed(main).map_err(|e| e.to_string())?;
        let mut chunk_bytes = Vec::with_capacity(chunks.len());
        for (_, chunk) in chunks.iter() {
            chunk_bytes.push(read_indexed(chunk).map_err(|e| e.to_string())?);
        }
        modforge_core::tex::kcd::assemble_parts(main_bytes, trimmed, &chunk_bytes)
            .map_err(|e| e.to_string())
    };
    match color_main {
        Some(main) => {
            let color = assemble(main, &mut color_chunks, false)?;
            let alpha = match alpha_main {
                Some(alpha) => Some(assemble(alpha, &mut alpha_chunks, true)?),
                None => None,
            };
            Ok((color, alpha))
        }
        None => match alpha_main {
            Some(main) => Ok((assemble(main, &mut alpha_chunks, true)?, None)),
            None => Err("no main .dds (or .dds.a) in this split set".to_owned()),
        },
    }
}

/// Export one texture set to image bytes (detail Save-as
/// and bulk export share this): DDS sets through the tex
/// engine's exporter, raster textures re-encoded plainly.
fn export_texture_set(
    set: &[IndexedFile],
    inner: &str,
    format: modforge_core::tex::convert::ImageFormat,
) -> Result<Vec<u8>, String> {
    if set.len() == 1 && !modforge_core::files::is_split_dds_member(&set[0].inner) {
        let bytes = read_indexed(&set[0]).map_err(|e| e.to_string())?;
        let rgba = modforge_core::tex::codec::decode_raster(&bytes).map_err(|e| e.to_string())?;
        return modforge_core::tex::convert::encode_raster(&rgba, format)
            .map_err(|e| e.to_string());
    }
    let (color, alpha) = assemble_texture_dds(set)?;
    let is_id = inner
        .rsplit('/')
        .next()
        .unwrap_or(inner)
        .to_ascii_lowercase()
        .contains("_id.dds");
    let outputs =
        modforge_core::tex::convert::encode_export(&color, alpha.as_ref(), is_id, format, false)
            .map_err(|e| e.to_string())?;
    outputs
        .into_iter()
        .find(|(suffix, _)| suffix.is_empty())
        .map(|(_, bytes)| bytes)
        .ok_or_else(|| "export produced no image".to_owned())
}

/// Decode the selected texture, assembling its split-DDS
/// set from the indexed parts (pak or loose). The colour
/// main wins; an alpha-only set previews the alpha
/// companion. Returns every mip level plus a
/// format/parts/diagnosis note, or the reason no preview
/// is possible. Classification, format detection and set
/// diagnosis are the typed set unit's — the same facts
/// `--validate` and `tex info` report.
/// List thumbnail for one texture row: smallest-mip
/// decode from the main part alone (split `.1..N` larger
/// mips are never read); raster textures downscale after
/// a size-capped decode. `None` = placeholder.
fn decode_thumbnail_entry(entry: &IndexedFile) -> Option<modforge_core::tex::codec::Rgba> {
    use modforge_core::tex::set::{part_kind, PartKind};
    if entry.size > 64 * 1024 * 1024 {
        return None;
    }
    let bytes = read_indexed(entry).ok()?;
    match part_kind(&entry.inner) {
        Some((_, PartKind::Main)) => {
            modforge_core::tex::thumbnail::decode_thumbnail_dds(&bytes, false, 48).ok()
        }
        Some((_, PartKind::AlphaMain)) => {
            modforge_core::tex::thumbnail::decode_thumbnail_dds(&bytes, true, 48).ok()
        }
        Some(_) => None,
        None => {
            let rgba = modforge_core::tex::codec::decode_raster(&bytes).ok()?;
            Some(modforge_core::tex::thumbnail::downscale(rgba, 48))
        }
    }
}

fn decode_texture_set(
    set: Vec<IndexedFile>,
) -> Result<(Vec<modforge_core::tex::codec::Rgba>, String), String> {
    use modforge_core::tex::set::{
        chains_from_members, diagnose_set, part_kind, OrphanPolicy, PartKind,
    };
    // Raster texture (.tif/.tiff): single file, no set.
    if set.len() == 1 && !modforge_core::files::is_split_dds_member(&set[0].inner) {
        let entry = &set[0];
        if entry.size > 512 * 1024 * 1024 {
            return Err(format!(
                "Preview unavailable: texture is {} (clone/extract still work).",
                modforge_core::util::human_bytes(entry.size)
            ));
        }
        let bytes = read_indexed(entry).map_err(|e| format!("Preview unavailable: {e}"))?;
        let rgba = modforge_core::tex::codec::decode_raster(&bytes)
            .map_err(|e| format!("Preview unavailable: {e}"))?;
        let note = format!("{}×{} · raster texture", rgba.width, rgba.height);
        return Ok((vec![rgba], note));
    }
    let members: Vec<(String, u64)> = set
        .iter()
        .map(|member| (member.inner.clone(), member.size))
        .collect();
    let mut color_main = None;
    let mut alpha_main = None;
    let mut color_chunks: Vec<(u32, IndexedFile)> = Vec::new();
    let mut alpha_chunks: Vec<(u32, IndexedFile)> = Vec::new();
    for member in set {
        match part_kind(&member.inner) {
            Some((_, PartKind::Main)) => color_main = Some(member),
            Some((_, PartKind::AlphaMain)) => alpha_main = Some(member),
            Some((_, PartKind::Colour(n))) => color_chunks.push((n, member)),
            Some((_, PartKind::Alpha(n))) => alpha_chunks.push((n, member)),
            // Inert parts are diagnosed below, never assembled.
            _ => {}
        }
    }
    let alpha_present = alpha_main.is_some() || !alpha_chunks.is_empty();
    let alpha_entry = alpha_main.clone();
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
    let total: u64 = members.iter().map(|(_, size)| size).sum();
    if total > 512 * 1024 * 1024 {
        return Err(format!(
            "Preview unavailable: texture set is {} (clone/extract still work).",
            modforge_core::util::human_bytes(total)
        ));
    }
    let part_count = members.len();
    let main_bytes = read_indexed(&main).map_err(|e| format!("Preview unavailable: {e}"))?;
    let mut chunk_bytes = Vec::with_capacity(chunks.len());
    for (_, chunk) in &chunks {
        chunk_bytes.push(read_indexed(chunk).map_err(|e| format!("Preview unavailable: {e}"))?);
    }
    // Diagnosis from names+sizes+header prefixes (alpha
    // prefix only: the companion payload is not previewed).
    let alpha_prefix = alpha_entry.as_ref().and_then(|entry| {
        read_indexed_prefix(entry, 144)
            .ok()
            .map(|b| (b, entry.size))
    });
    let (colour_chain, alpha_chain) = chains_from_members(
        members.iter().map(|(name, size)| (name.as_str(), *size)),
        (!alpha_only).then_some((&main_bytes[..main_bytes.len().min(148)], main.size)),
        if alpha_only {
            Some((&main_bytes[..main_bytes.len().min(144)], main.size))
        } else {
            alpha_prefix
                .as_ref()
                .map(|(bytes, size)| (bytes.as_slice(), *size))
        },
    );
    let problems = diagnose_set(
        &colour_chain,
        &alpha_chain,
        OrphanPolicy::Report,
        &|_, _| false,
    );
    let header = if alpha_only {
        alpha_chain.header.as_ref()
    } else {
        colour_chain.header.as_ref()
    };
    let dds = modforge_core::tex::kcd::assemble_parts(main_bytes, trimmed_magic, &chunk_bytes)
        .map_err(|e| format!("Preview unavailable: {e}"))?;
    let mips = modforge_core::tex::codec::decode_dds_mips_obj(&dds)
        .map_err(|e| format!("Preview unavailable: {e}"))?;
    let format = header.and_then(|h| h.format.as_ref()).map_or_else(
        || modforge_core::tex::codec::dds_info(&dds),
        |f| {
            let header = header.expect("format came from the header");
            format!(
                "{} · {}×{} · {} mip(s)",
                f.label,
                header.width,
                header.height,
                header.mips.unwrap_or(1)
            )
        },
    );
    let mut note = format!(
        "{format} · {} · {}",
        if part_count > 1 {
            format!("split set of {part_count} part(s)")
        } else {
            "single DDS".to_owned()
        },
        modforge_core::util::human_bytes(total)
    );
    if alpha_only {
        note.push_str(" · alpha companion (no colour main in set)");
    } else if alpha_present {
        note.push_str(" · alpha companion present (not shown; clone/extract carry the whole set)");
    }
    if let Some(header) = header {
        for odd in &header.notes {
            use std::fmt::Write as _;
            let _ = write!(note, " · {odd}");
        }
    }
    for problem in &problems {
        use std::fmt::Write as _;
        let _ = write!(note, " · ⚠ {problem}");
    }
    Ok((mips, note))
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

/// One row detail's raw section parameters: the row
/// identity and anchor, the containing-file label shown
/// while resolving, dirty guards, and how to resolve
/// the containing file on a worker when expanded.
pub(super) struct RowRawRequest<'a> {
    pub key: crate::app::RowRawKey,
    pub anchor: modforge_core::row_anchor::RowAnchor,
    pub containing: String,
    pub typed_dirty: bool,
    pub stale_note: Option<String>,
    pub resolve: RowResolve<'a>,
}

/// Containing-file resolution inputs, borrowed for the
/// frame; cloned only when the worker actually spawns.
pub(super) enum RowResolve<'a> {
    Item {
        root: PathBuf,
        root_is_mod: bool,
        item: &'a modforge_core::model::ModItem,
    },
    Lang {
        root: PathBuf,
        language: modforge_core::language::Language,
        key: &'a str,
    },
}

/// Which typed pool a saved containing file belongs to.
enum RowPoolSource {
    BaseGame,
    Mod(usize),
    /// Save-as elsewhere: a copy, no pool refresh.
    Unknown,
}

impl RowPoolSource {
    const fn from_mod_index(source: Option<usize>) -> Self {
        match source {
            Some(index) => RowPoolSource::Mod(index),
            None => RowPoolSource::BaseGame,
        }
    }
}

/// Owned form of [`RowResolve`] for the worker thread.
enum RowResolveJob {
    Item {
        root: PathBuf,
        root_is_mod: bool,
        item: Box<modforge_core::model::ModItem>,
    },
    Lang {
        root: PathBuf,
        language: modforge_core::language::Language,
        key: String,
    },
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

/// One typed scene field: fixed label column (layout never
/// shifts while typing), the attribute edited in place.
/// Transform fields warn inline while non-numeric — typing
/// through intermediate states stays possible, the warning
/// is the guard, like the summary's.
fn scene_field_ui(
    ui: &mut egui::Ui,
    node: &mut XmlNode,
    field: &modforge_core::formats::SceneField,
) -> bool {
    let Some((_, value)) = node.attrs.iter_mut().find(|(name, _)| *name == field.attr) else {
        return false;
    };
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_sized([110.0, 20.0], egui::Label::new(&field.attr));
        let width = (ui.available_width() - 24.0).max(80.0);
        if ui
            .add(egui::TextEdit::singleline(value).desired_width(width))
            .changed()
        {
            changed = true;
        }
        if field.numeric && !modforge_core::formats::valid_transform(value) {
            ui.label(egui::RichText::new("⚠").color(WARNING))
                .on_hover_text("Not a numeric vector (e.g. 1,2,3)");
        }
    });
    changed
}

enum FileAction {
    OpenEditor,
    ShowInFiles,
    Save,
    SaveAs,
    CopyXml,
    Clone,
    Extract,
    ExportGlb,
    OpenBlender,
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.char_indices()
        .nth(max)
        .map_or_else(|| text.to_owned(), |(i, _)| text[..i].to_owned())
}

/// Row anchor threaded through the XML tree: remaining
/// child-index path from the current node to the
/// highlighted row element (empty slice = this node is
/// the row), plus the scroll-once flag. Ancestors on
/// the path open by default under a fresh id, so a node
/// the user collapsed in another file cannot hide it.
struct XmlAnchor<'a> {
    path: Option<&'a [usize]>,
    scroll_pending: &'a mut bool,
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
    anchor: &mut XmlAnchor<'_>,
) -> bool {
    let mut remove_self = false;
    let highlighted = anchor.path.is_some_and(<[usize]>::is_empty);
    let header = if node.children.is_empty() {
        node.summary()
    } else {
        format!("{} ({} children)", node.tag, node.children.len())
    };
    let header = if highlighted {
        egui::RichText::new(header)
            .strong()
            .background_color(WARNING)
            .color(egui::Color32::BLACK)
    } else {
        egui::RichText::new(header)
    };
    let on_anchor_path = anchor.path.is_some();
    let response = egui::CollapsingHeader::new(header)
        .id_salt((path.as_str(), on_anchor_path))
        .default_open(is_root || anchor.path.is_some_and(|path| !path.is_empty()))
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
                let child_path = match anchor.path {
                    Some([next, rest @ ..]) if *next == i => Some(rest),
                    _ => None,
                };
                if xml_element_ui(
                    ui,
                    child,
                    path,
                    false,
                    drafts,
                    changed,
                    &mut XmlAnchor {
                        path: child_path,
                        scroll_pending: anchor.scroll_pending,
                    },
                ) {
                    remove_child = Some(i);
                }
            }
            path.truncate(base);
            if let Some(i) = remove_child {
                node.children.remove(i);
            }
        });
    if highlighted && *anchor.scroll_pending {
        response
            .header_response
            .scroll_to_me(Some(egui::Align::Center));
        *anchor.scroll_pending = false;
    }
    remove_self
}

/// One XSD form field row: label (+ required `*`, type),
/// typed editor, live problem. Edits collect into
/// `edits` (path, attr, value) for the caller to apply.
fn xsd_field_ui(
    ui: &mut egui::Ui,
    location: &str,
    row: &modforge_core::xsd::XsdFormRow,
    field: &modforge_core::xsd::XsdFormField,
    edits: &mut Vec<(Vec<usize>, String, Option<String>)>,
) {
    use modforge_core::xsd::FormFieldKind;
    let attr = &field.attr;
    ui.horizontal(|ui| {
        ui.add_sized(
            [150.0, 20.0],
            egui::Label::new(format!(
                "{}{} ({})",
                attr.name,
                if attr.required { " *" } else { "" },
                attr.ty
            )),
        );
        match (&field.value, attr.field_kind()) {
            (None, _) => {
                muted_small(ui, "(absent)");
                if ui.button("Add").clicked() {
                    let value = attr
                        .fixed
                        .clone()
                        .or_else(|| attr.default.clone())
                        .or_else(|| attr.enumeration.first().cloned())
                        .unwrap_or_default();
                    edits.push((row.path.clone(), attr.name.clone(), Some(value)));
                }
            }
            (Some(value), FormFieldKind::Enum) => {
                let mut chosen = value.clone();
                egui::ComboBox::from_id_salt(("xsd_enum", location, &row.path, &attr.name))
                    .selected_text(chosen.clone())
                    .show_ui(ui, |ui| {
                        for option in &attr.enumeration {
                            ui.selectable_value(&mut chosen, option.clone(), option);
                        }
                    });
                if chosen != *value {
                    edits.push((row.path.clone(), attr.name.clone(), Some(chosen)));
                }
            }
            (Some(value), FormFieldKind::Boolean) => {
                let mut checked = matches!(value.as_str(), "true" | "1");
                if ui.checkbox(&mut checked, "").changed() {
                    edits.push((
                        row.path.clone(),
                        attr.name.clone(),
                        Some(if checked { "true" } else { "false" }.into()),
                    ));
                }
            }
            (Some(value), _) => {
                let mut text = value.clone();
                let width = (ui.available_width() - 70.0).max(80.0);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut text)
                        .desired_width(width)
                        .id(egui::Id::unique((
                            "xsd_field",
                            location,
                            &row.path,
                            &attr.name,
                        ))),
                );
                if response.changed() {
                    edits.push((row.path.clone(), attr.name.clone(), Some(text)));
                }
            }
        }
        if field.value.is_some() && !attr.required && ui.button("✕").clicked() {
            edits.push((row.path.clone(), attr.name.clone(), None));
        }
    });
    if let Some(problem) = &field.problem {
        ui.label(
            egui::RichText::new(format!("⚠ {problem}"))
                .color(WARNING)
                .size(12.0),
        );
    }
    if let Some(pattern) = &attr.pattern {
        muted_small(ui, format!("pattern {pattern} (not verified)"));
    }
}
