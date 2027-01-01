//! Shared page widgets and small helpers.

use super::{cfg, Language, PathBuf, ACCENT, DANGER, MUTED, SURFACE, TEXT, TITLEBAR, WARNING};

pub(in crate::pages) fn fnv_hash(parts: impl Iterator<Item = impl AsRef<[u8]>>) -> u64 {
    let mut hash = modforge_core::util::fnv1a(&[]);
    for part in parts {
        hash = modforge_core::util::fnv1a_update(hash, part.as_ref());
        hash = modforge_core::util::fnv1a_update(hash, &[0xff]);
    }
    hash
}

pub(in crate::pages) fn cfg_doc_hash(doc: &cfg::CfgDocument) -> u64 {
    use cfg::CfgLine;
    fnv_hash(doc.lines.iter().flat_map(|line| {
        let (tag, a, b, c): (&[u8], &str, &str, &str) = match line {
            CfgLine::Setting {
                key,
                value,
                comment,
            } => (b"s", key, value, comment.as_deref().unwrap_or("")),
            CfgLine::Bind {
                key,
                command,
                comment,
            } => (b"b", key, command, comment.as_deref().unwrap_or("")),
            CfgLine::Raw(text) => (b"r", text, "", ""),
        };
        [tag, a.as_bytes(), b.as_bytes(), c.as_bytes()]
    }))
}

/// Search/filter text field with an ✕ clear button (shown only when
/// there is text to clear). Returns true when the text changed.
pub fn search_field(
    ui: &mut egui::Ui,
    text: &mut String,
    hint: &str,
    width: f32,
    id_source: Option<&str>,
) -> bool {
    let mut edit = egui::TextEdit::singleline(text)
        .hint_text(hint)
        .desired_width(width);
    if let Some(id) = id_source {
        // Exact id (not id_source/make_persistent_id): Ctrl+F
        // request_focus(Id::unique(search_id)) and the list
        // keyboard focus guard must name this same widget.
        edit = edit.id(egui::Id::unique(id));
    }
    let edited = ui.add(edit).changed();
    let cleared = !text.is_empty() && small_hover_button(ui, "✕", "Clear search");
    if cleared {
        text.clear();
    }
    edited || cleared
}

/// Browser list keyboard: Up/Down move the selection,
/// Enter opens/activates it (per kind). Consumed only with
/// no modifiers and focus nowhere or in the kind's own
/// search field — arrows/Enter in a detail editor, combo
/// or button keep their widget meaning. The modal guard
/// is the caller's (`App::list_keyboard`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKey {
    Up,
    Down,
    Enter,
}

pub fn list_key(ui: &egui::Ui, search_id: &str) -> Option<ListKey> {
    let focused = ui.ctx().memory(egui::Memory::focused);
    if focused.is_some_and(|id| id != egui::Id::unique(search_id)) {
        return None;
    }
    ui.ctx().input_mut(|i| {
        if i.modifiers.alt || i.modifiers.command || i.modifiers.ctrl || i.modifiers.shift {
            return None;
        }
        if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
            Some(ListKey::Down)
        } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
            Some(ListKey::Up)
        } else if i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) {
            Some(ListKey::Enter)
        } else {
            None
        }
    })
}

/// Position after an Up/Down step in a filtered list:
/// clamped at both ends (no wrap — wrapping from the last
/// row of a 26k list to the first reads as a bug), and
/// from no selection Down lands on the first row, Up on
/// the last.
pub fn stepped_pos(current: Option<usize>, len: usize, down: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match current {
        None if down => 0,
        None => len - 1,
        Some(pos) if down => (pos + 1).min(len - 1),
        Some(pos) => pos.saturating_sub(1),
    })
}

/// The one count shape on every kind's status line:
/// shown (after search/filter) / total (the kind's row
/// universe in the loaded source).
pub fn kind_count(shown: usize, total: usize, noun: &str) -> String {
    format!("{shown} / {total} {noun}")
}

/// Filtered row indices cached by search text, shared by the
/// Audio/Materials/ADB/Scripts lists (was four copies). Rebuilt
/// only when the search text changed; callers clear the cache
/// when the entry list is replaced. Rows are `IndexRows` (Arc)
/// like Files/Lang/Items, so a page whose closures need
/// `&mut self` clones the Arc instead of taking the cache out
/// and restoring it (the restore could resurrect stale rows).
pub fn ensure_filtered<T>(
    cache: &mut Option<(String, super::IndexRows)>,
    search: &str,
    entries: &[T],
    matches: impl Fn(&T, &str) -> bool,
) {
    if cache.as_ref().is_some_and(|(text, _)| text == search) {
        return;
    }
    let indices: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| matches(e, search))
        .map(|(i, _)| i)
        .collect();
    *cache = Some((search.to_owned(), indices.into()));
}

/// [`ensure_filtered`] for the ~300k-row base-game Audio list
/// (voiceover): parallel chunks past a threshold, order
/// preserved by joining chunk results in chunk order (same
/// pattern as the Files type filter). Small lists stay
/// inline. Separate from the shared helper because the
/// Materials/ADB entry docs are not `Sync`.
pub fn ensure_filtered_parallel<K: PartialEq + Clone, T: Sync>(
    cache: &mut Option<(K, super::IndexRows)>,
    key: &K,
    entries: &[T],
    matches: impl Fn(&T) -> bool + Sync,
) {
    if cache.as_ref().is_some_and(|(cached, _)| cached == key) {
        return;
    }
    const PARALLEL_MIN: usize = 20_000;
    const CHUNK: usize = 8_192;
    let indices: Vec<usize> = if entries.len() < PARALLEL_MIN {
        entries
            .iter()
            .enumerate()
            .filter(|(_, e)| matches(e))
            .map(|(i, _)| i)
            .collect()
    } else {
        let chunks: Vec<usize> = (0..entries.len().div_ceil(CHUNK)).collect();
        let results = modforge_core::util::parallel_slots(
            &chunks,
            usize::MAX,
            modforge_core::util::PanicPolicy::Resume,
            |chunk| {
                let start = chunk * CHUNK;
                let end = (start + CHUNK).min(entries.len());
                (start..end)
                    .filter(|&i| matches(&entries[i]))
                    .collect::<Vec<usize>>()
            },
        );
        results.into_iter().flatten().flatten().collect()
    };
    *cache = Some((key.clone(), indices.into()));
}

/// Undo/Redo buttons + Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y, shared
/// by the item/lang editors, STORM and Config (was three
/// copies). Buttons render inline in the caller's row; `hint`
/// adds the muted shortcut note after them. Keys are consumed
/// only when no text field has focus (focused fields keep
/// egui's own undo), and consumed even when the matching
/// direction is unavailable, as all three copies did.
/// Returns `(do_undo, do_redo)`; both can be true (button +
/// key in one frame) and callers let undo win, as before.
pub fn undo_redo_buttons(
    ui: &mut egui::Ui,
    undo_label: &str,
    redo_label: &str,
    can_undo: bool,
    can_redo: bool,
    hint: Option<&str>,
) -> (bool, bool) {
    let mut do_undo = ui
        .add_enabled(can_undo, egui::Button::new(undo_label))
        .clicked();
    let mut do_redo = ui
        .add_enabled(can_redo, egui::Button::new(redo_label))
        .clicked();
    if let Some(hint) = hint {
        ui.label(egui::RichText::new(hint).color(MUTED).size(11.0));
    }
    if ui.ctx().memory(|m| m.focused().is_none()) {
        let (u, r) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z),
                i.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::Z,
                ) || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y),
            )
        });
        do_undo |= u && can_undo;
        do_redo |= r && can_redo;
    }
    (do_undo, do_redo)
}

pub fn header(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(22.0).strong().color(TEXT));
    ui.add_space(8.0);
}

/// Chrome height reserved above every Browser kind's
/// list/detail columns (header, note, kind/toggle row,
/// controls row, status line). One constant for all nine
/// kinds: per-page copies of this number are how list tops
/// drifted apart between kinds.
pub const KIND_LIST_RESERVED: f32 = 210.0;

/// Not-loaded note for the file-backed kinds, identical
/// wording on each (Items/Localization keep their localized
/// notes, Scripts its Settings-LUA wording).
pub const LOAD_NOTE: &str =
    "Nothing loads by itself — Load, open a folder/pak, or Load now in Settings.";

/// Shared page scaffold (Items layout): title, one single-line
/// note, then the page's picker/button/selector row and its
/// fixed list/detail columns. The note never wraps, so the
/// controls below it never move between pages or locales.
pub fn page_header(ui: &mut egui::Ui, title: &str, note: &str) {
    header(ui, title);
    page_header_note(ui, note);
}

fn page_header_note(ui: &mut egui::Ui, note: &str) {
    if !note.is_empty() {
        ui.add(
            egui::Label::new(egui::RichText::new(note).color(MUTED).size(12.0))
                .wrap_mode(egui::TextWrapMode::Truncate),
        )
        .on_hover_text(note);
        ui.add_space(4.0);
    }
}

/// Browser scaffold header: title left, one action button
/// right on the same row (Load all kinds — it used to sit
/// on its own row under the kind tabs, pushing every kind's
/// list down), then the one-line note. Returns true when
/// the action was clicked.
pub fn page_header_with_action(
    ui: &mut egui::Ui,
    title: &str,
    note: &str,
    action: &str,
    action_hover: &str,
) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).size(22.0).strong().color(TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            clicked = ui.button(action).on_hover_text(action_hover).clicked();
        });
    });
    ui.add_space(8.0);
    page_header_note(ui, note);
    clicked
}

/// Browser kind scaffold, shared by every kind so they all
/// look the same by default: one fixed-height controls row,
/// then one always-allocated status line, then the
/// list/detail columns. Kinds used to differ by a source
/// label present only after loading, warning labels that
/// wrapped, or an extra spacer — each pushed that kind's
/// list a bit further down than its neighbours.
pub fn kind_controls(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(30.0);
        add_contents(ui);
    });
}

/// The shared list column: ~42% of the page, at least 280px,
/// detail fills the rest. Every kind used to spell the same
/// width math out (a fixed 400px list + shrink-wrapped
/// detail jumped around with label lengths).
pub fn list_width(ui: &egui::Ui) -> f32 {
    (ui.available_width() * 0.42).max(280.0)
}

/// Fixed-width list column: allocates exactly `width`
/// (same `list_width` math on every page/kind) and clips
/// content to it, so a long row name can never widen the
/// column and push the detail pane around. Plain
/// `ui.vertical` + `set_width` did not enforce this: a
/// selectable label wider than the column expanded it.
pub fn list_column_ui<R>(
    ui: &mut egui::Ui,
    width: f32,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let height = ui.available_height();
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_width(width);
            ui.set_min_width(width);
            ui.set_max_width(width);
            let clip = ui.max_rect().intersect(ui.clip_rect());
            ui.set_clip_rect(clip);
            body(ui)
        },
    )
    .inner
}

/// Fixed detail column: allocates exactly the remaining
/// width and clips to it, like `list_column_ui` for the
/// list. Plain `ui.vertical` + `set_width(available)`
/// let a long unbreakable path (pak location in the
/// detail header) widen the column and push the whole
/// right side over; the allocation cannot grow.
pub fn detail_column_ui<R>(
    ui: &mut egui::Ui,
    id_salt: &'static str,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let width = ui.available_width().max(0.0);
    let height = ui.available_height().max(0.0);
    list_column_ui(ui, width, |ui| {
        // The detail pane scrolls on its own, independently
        // of the list and of the page: Browser itself never
        // page-scrolls (see app shell), so a tall typed
        // section + raw section stays inside this viewport
        // instead of pushing the whole page down. Kinds
        // must not nest another whole-detail scroll inside.
        egui::ScrollArea::vertical()
            .id_salt(id_salt)
            .auto_shrink([false, false])
            .max_height(height)
            .min_scrolled_height(height)
            .show(ui, body)
            .inner
    })
}

/// Selectable/copyable text (detail-heading paths/names):
/// a real egui label with text selection on, wrapping
/// inside its column. The painted `truncated_label`
/// cannot be selected, and a truncated galley would copy
/// only the visible part — paths need the whole string.
pub fn selectable_text_label(
    ui: &mut egui::Ui,
    text: &str,
    size: f32,
    color: egui::Color32,
) -> egui::Response {
    ui.add(egui::Label::new(egui::RichText::new(text).size(size).color(color)).selectable(true))
}

/// One line of text in exactly `width` px, truncated
/// with an ellipsis by pixel width (full text on hover
/// at the call site). For row extras and detail headers
/// whose long paths must never widen their column.
pub fn truncated_label(
    ui: &mut egui::Ui,
    text: &str,
    width: f32,
    font: egui::FontId,
    color: egui::Color32,
) -> egui::Response {
    let width = width.min(ui.available_width()).max(0.0);
    let height = font.size + 4.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let mut job = egui::text::LayoutJob {
            wrap: egui::text::TextWrapping {
                max_width: width.max(0.0),
                max_rows: 1,
                break_anywhere: false,
                overflow_character: Some('…'),
            },
            ..Default::default()
        };
        job.append(
            text,
            0.0,
            egui::text::TextFormat {
                font_id: font,
                color,
                ..Default::default()
            },
        );
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let pos = egui::pos2(rect.min.x, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(pos, galley, color);
    }
    response
}

/// One list row label in exactly `width` px: text is
/// truncated with an ellipsis by pixel width (character
/// budgets misjudge proportional fonts and long names
/// widened the list), full text stays on hover at the
/// call site. Selected/hover painting matches
/// `selectable_label`.
pub fn list_selectable(
    ui: &mut egui::Ui,
    selected: bool,
    text: &str,
    width: f32,
) -> egui::Response {
    let font = ui
        .style()
        .text_styles
        .get(&egui::TextStyle::Body)
        .cloned()
        .unwrap_or_else(|| egui::FontId::proportional(14.0));
    list_selectable_font(ui, selected, text, width, font, TEXT)
}

pub fn list_selectable_font(
    ui: &mut egui::Ui,
    selected: bool,
    text: &str,
    width: f32,
    font: egui::FontId,
    color: egui::Color32,
) -> egui::Response {
    let width = width.min(ui.available_width()).max(0.0);
    let height = (font.size + 8.0).max(22.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact_selectable(&response, selected);
        if selected || response.hovered() {
            ui.painter()
                .rect_filled(rect, visuals.corner_radius, visuals.bg_fill);
        }
        let mut job = egui::text::LayoutJob {
            wrap: egui::text::TextWrapping {
                max_width: (width - 8.0).max(0.0),
                max_rows: 1,
                break_anywhere: false,
                overflow_character: Some('…'),
            },
            ..Default::default()
        };
        job.append(
            text,
            0.0,
            egui::text::TextFormat {
                font_id: font,
                color: if selected {
                    visuals.text_color()
                } else {
                    color
                },
                ..Default::default()
            },
        );
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let pos = egui::pos2(rect.min.x + 4.0, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(pos, galley, color);
    }
    response
}

/// The status line under the controls row: exactly one
/// 12px line, allocated whether or not there is text, so
/// the list top never moves between kinds or load states.
/// Long text truncates; the full text is on hover.
pub fn kind_status_line(ui: &mut egui::Ui, text: Option<(&str, egui::Color32)>) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        egui::vec2(width, 16.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_height(16.0);
            if let Some((text, color)) = text {
                ui.add(
                    egui::Label::new(egui::RichText::new(text).color(color).size(12.0))
                        .wrap_mode(egui::TextWrapMode::Truncate),
                )
                .on_hover_text(text);
            }
        },
    );
    ui.add_space(8.0);
}

/// Warning variant of the status line (Scripts entry-point /
/// missing-LoadScript warnings live here instead of wrapping
/// labels above the list).
pub fn kind_warning_line(ui: &mut egui::Ui, text: Option<&str>) {
    kind_status_line(ui, text.map(|t| (t, WARNING)));
}

/// Detail-pane placeholder while a preview/detail computes on
/// a worker: blank framed area + spinner + "(Loading)", like
/// the audio waveform's blank bar. The pane keeps its shape,
/// then the real content swaps in.
pub fn loading_placeholder(ui: &mut egui::Ui, height: f32) {
    egui::Frame::new()
        .fill(SURFACE)
        .corner_radius(8.0)
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(height.max(80.0));
            ui.vertical_centered(|ui| {
                ui.add_space((height / 2.0 - 24.0).max(8.0));
                ui.spinner();
                ui.label(egui::RichText::new("(Loading)").color(MUTED));
            });
        });
}

pub fn card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(SURFACE)
        .corner_radius(10.0)
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            // Cards span the available width instead of hugging their
            // widest child at whatever the default window size was.
            ui.set_min_width(ui.available_width());
            if !title.is_empty() {
                ui.label(egui::RichText::new(title).size(16.0).strong().color(ACCENT));
                ui.add_space(8.0);
            }
            body(ui);
        });
    ui.add_space(12.0);
}

pub fn colored_button(
    ui: &mut egui::Ui,
    text: &str,
    fill: egui::Color32,
    size: Option<egui::Vec2>,
) -> egui::Response {
    let button = egui::Button::new(egui::RichText::new(text).strong().color(TITLEBAR))
        .fill(fill)
        .corner_radius(6.0);
    match size {
        Some(size) => ui.add_sized(size, button),
        None => ui.add(button),
    }
}

pub fn primary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    colored_button(ui, text, ACCENT, None)
}

pub fn primary_button_sized(ui: &mut egui::Ui, text: &str, size: egui::Vec2) -> egui::Response {
    colored_button(ui, text, ACCENT, Some(size))
}

pub fn danger_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    colored_button(ui, text, DANGER, None)
}

pub fn danger_button_sized(ui: &mut egui::Ui, text: &str, size: egui::Vec2) -> egui::Response {
    colored_button(ui, text, DANGER, Some(size))
}

pub fn combo_value<T: PartialEq + Clone, L: Into<egui::WidgetText>>(
    ui: &mut egui::Ui,
    id_salt: &'static str,
    label: &str,
    selected_text: impl Into<egui::WidgetText>,
    value: &mut T,
    options: impl IntoIterator<Item = (T, L)>,
) {
    // Explicit label before the combo: egui renders a
    // ComboBox's own label AFTER the button, so it looked
    // like it belonged to the next selector on the row.
    // Empty label = caller already printed one (grid rows).
    let label = (!label.is_empty()).then(|| ui.label(label));
    let response = egui::ComboBox::from_id_salt(id_salt)
        .selected_text(selected_text)
        .show_ui(ui, |ui| {
            for (option, label) in options {
                ui.selectable_value(value, option, label);
            }
        })
        .response;
    if let Some(label) = label {
        response.labelled_by(label.id);
    }
}

pub fn language_selector(
    ui: &mut egui::Ui,
    id_salt: &'static str,
    label: &str,
    language: &mut Language,
) {
    combo_value(
        ui,
        id_salt,
        label,
        language.display_name(),
        language,
        Language::valid().map(|lang| (lang, lang.display_name())),
    );
}

pub fn vscroll(id_salt: &'static str, max_height: f32) -> egui::ScrollArea {
    egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .auto_shrink([false, false])
        .max_height(max_height)
}

pub fn vscroll_min(id_salt: &'static str, min_height: f32, max_height: f32) -> egui::ScrollArea {
    // Never force a viewport taller than the max: on a
    // small window that pushed Browser columns past the
    // bottom edge (the page itself no longer scrolls).
    vscroll(id_salt, max_height).min_scrolled_height(min_height.min(max_height))
}

/// Virtualized list rows with the shared scroll-restore
/// offset: only visible rows exist as widgets, and the
/// visible range is recorded for keyboard scrolling.
/// `row_count` is 0 while not loaded (prompt shows instead).
#[allow(
    clippy::too_many_arguments,
    reason = "one argument per scroll-area input; a struct would just rename them"
)]
pub fn vscroll_rows(
    ui: &mut egui::Ui,
    id_salt: &'static str,
    height: f32,
    scroll: Option<f32>,
    row_height: f32,
    row_count: usize,
    visible: &mut std::ops::Range<usize>,
    rows: impl FnMut(&mut egui::Ui, std::ops::Range<usize>),
) {
    let mut area = vscroll_min(id_salt, 320.0, height);
    if let Some(offset) = scroll {
        area = area.vertical_scroll_offset(offset);
    }
    let mut rows = rows;
    area.show_rows(ui, row_height, row_count, |ui, range| {
        *visible = range.clone();
        rows(ui, range);
    });
}

/// Cumulative row offsets from height estimates
/// (`offsets.len() == rows + 1`, starting at 0).
pub fn cumulative_offsets(heights: impl Iterator<Item = f32>) -> Vec<f32> {
    let mut offsets = vec![0.0f32];
    for h in heights {
        offsets.push(offsets.last().copied().unwrap_or(0.0) + h);
    }
    offsets
}

/// Rows intersecting `[view_min, view_max]` in content
/// coordinates, given cumulative row `offsets`
/// (`offsets.len() == rows + 1`).
pub fn visible_range(offsets: &[f32], view_min: f32, view_max: f32) -> (usize, usize) {
    let rows = offsets.len().saturating_sub(1);
    let first = offsets
        .partition_point(|&y| y < view_min)
        .saturating_sub(1)
        .min(rows);
    let last = offsets.partition_point(|&y| y < view_max).min(rows);
    (first, last.max(first))
}

/// Flattened virtualization for rows inside a page-level
/// scroll (merge conflicts/.adb entries/pak conflicts): no
/// nested vertical scroll area — only rows near the page
/// viewport render, spacers stand in for the rest, and
/// auto-ids skip ahead so widget ids stay stable as the
/// rendered window slides (like `show_rows`). Rows render
/// at natural height, so a height-estimate error only
/// shifts spacers, never clips. `offsets` comes from
/// [`cumulative_offsets`].
pub fn flattened_rows(
    ui: &mut egui::Ui,
    width: f32,
    offsets: &[f32],
    mut row: impl FnMut(&mut egui::Ui, usize),
) {
    let rows = offsets.len().saturating_sub(1);
    let total = offsets.last().copied().unwrap_or(0.0);
    let top = ui.cursor().top();
    let clip = ui.clip_rect();
    let (first, last) = visible_range(offsets, clip.min.y - top - 400.0, clip.max.y - top + 400.0);
    if first > 0 {
        ui.allocate_space(egui::vec2(width, offsets[first]));
    }
    ui.skip_ahead_auto_ids(first);
    for index in first..last {
        row(ui, index);
    }
    if last < rows {
        ui.allocate_space(egui::vec2(width, total - offsets[last]));
    }
}

/// Truncate to `keep` chars + '…' when longer than `limit`
/// chars. Takes/returns `Cow`: borrowed row labels that fit
/// (the common case) allocate nothing — callers used to clone
/// the full path per visible row per frame just to pass it in,
/// plus a second clone for the hover text. Owned input that
/// fits is returned as-is, so `format!` callers don't copy.
pub fn truncate_ellipsis(
    text: std::borrow::Cow<'_, str>,
    limit: usize,
    keep: usize,
) -> std::borrow::Cow<'_, str> {
    // One pass: byte offset where char `keep` starts, and
    // whether a char past `limit` exists.
    let mut keep_end = text.len();
    let mut over = false;
    for (n, (i, _)) in text.char_indices().enumerate() {
        if n == keep {
            keep_end = i;
        }
        // Char index `limit` existing means count > limit.
        if n >= limit {
            over = true;
            if n >= keep {
                break;
            }
        }
    }
    if !over {
        return text;
    }
    let mut text = text.into_owned();
    text.truncate(keep_end);
    text.push('…');
    text.into()
}

/// One Related row: class, clickable label, muted detail.
pub fn related_row(ui: &mut egui::Ui, class: &str, label: &str, detail: &str) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        muted_small(ui, class);
        clicked = ui.selectable_label(false, label).clicked();
        ui.label(
            egui::RichText::new(detail)
                .color(MUTED)
                .size(11.0)
                .monospace(),
        );
    });
    clicked
}

/// Collapsed-by-default Related section (items + localisation).
pub(in crate::pages) fn related_section(
    ui: &mut egui::Ui,
    count: usize,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    body: impl FnOnce(&mut egui::Ui),
) {
    egui::CollapsingHeader::new(
        egui::RichText::new(format!("Related ({count})"))
            .strong()
            .color(ACCENT),
    )
    .id_salt(id_salt)
    .default_open(false)
    .show(ui, body);
}

/// Filled rounded frame (config rows, merge groups, mod cards).
pub(in crate::pages) fn filled_frame(
    fill: egui::Color32,
    radius: f32,
    margin: (i8, i8),
) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(radius)
        .inner_margin(egui::Margin::symmetric(margin.0, margin.1))
}

/// Entity Name/Script rows (edit + new forms); returns Pick clicked.
pub fn entity_form(
    ui: &mut egui::Ui,
    name: &mut String,
    name_hint: &str,
    script: &mut String,
    script_hint: &str,
    show_pick: bool,
) -> bool {
    ui.horizontal(|ui| {
        ui.label("Name");
        ui.add(
            egui::TextEdit::singleline(name)
                .hint_text(name_hint)
                .desired_width(300.0),
        );
    });
    let mut pick = false;
    ui.horizontal(|ui| {
        ui.label("Script");
        ui.add(
            egui::TextEdit::singleline(script)
                .hint_text(script_hint)
                .desired_width(420.0),
        );
        if show_pick && ui.button("Pick .lua…").clicked() {
            pick = true;
        }
    });
    pick
}

pub fn muted_label(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.colored_label(MUTED, text.into());
}

/// Strong accent section heading inside a page/card.
pub fn section_label(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(egui::RichText::new(text).strong().color(ACCENT));
}

/// Muted 12px note text.
pub fn muted_small(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(egui::RichText::new(text).color(MUTED).size(12.0));
}

/// One warning line for a list of findings (novel shapes,
/// lossy round-trip shapes); nothing when the list is empty.
pub fn warning_line(ui: &mut egui::Ui, prefix: &str, items: &[String]) {
    if !items.is_empty() {
        ui.label(
            egui::RichText::new(format!("{prefix}: {}", items.join(", ")))
                .color(WARNING)
                .size(12.0),
        );
    }
}

pub const CFG_RED: egui::Color32 = egui::Color32::from_rgb(255, 70, 70);

pub fn cfg_badge(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    egui::Frame::new()
        .fill(egui::Color32::from_rgba_unmultiplied(
            color.r(),
            color.g(),
            color.b(),
            28,
        ))
        .stroke(egui::Stroke::new(1.0, color))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(color).size(11.0).strong());
        });
}

pub(in crate::pages) fn cfg_duplicate_badge(ui: &mut egui::Ui, a: &cfg::CfgLineAnalysis) {
    let label = match a.duplicate {
        cfg::DuplicateState::Unique => return,
        cfg::DuplicateState::Effective => "duplicate · effective",
        cfg::DuplicateState::Shadowed => "duplicate · shadowed",
    };
    cfg_badge(ui, label, CFG_RED);
}

pub(in crate::pages) fn cfg_badge_if(
    ui: &mut egui::Ui,
    count: usize,
    label: &str,
    color: egui::Color32,
) {
    if count > 0 {
        cfg_badge(ui, label, color);
    }
}

pub(in crate::pages) fn cfg_text_field(
    ui: &mut egui::Ui,
    text: &mut String,
    width: f32,
    color: egui::Color32,
    editable: bool,
) -> bool {
    // Read-only (system.cfg): selectable/copyable, not editable.
    ui.add(
        egui::TextEdit::singleline(text)
            .desired_width(width)
            .text_color(color)
            .interactive(editable),
    )
    .changed()
}

pub(in crate::pages) fn cfg_comment_field(
    ui: &mut egui::Ui,
    comment: &mut Option<String>,
    width: f32,
    editable: bool,
) -> bool {
    // Edit in place (cloning the comment per visible row per frame
    // was pure waste); an empty result collapses back to None.
    let was_none = comment.is_none();
    let c = comment.get_or_insert_with(String::new);
    let changed = ui
        .add(
            egui::TextEdit::singleline(c)
                .hint_text("; comment")
                .desired_width(width)
                .interactive(editable),
        )
        .changed();
    if (was_none || changed) && comment.as_deref().is_some_and(|c| c.trim().is_empty()) {
        *comment = None;
    }
    changed
}

/// False/true radio pair; returns true when either was clicked.
pub(in crate::pages) fn radio_pair(
    ui: &mut egui::Ui,
    value: &mut bool,
    false_label: &str,
    true_label: &str,
) -> bool {
    let false_clicked = ui.radio(!*value, false_label).clicked();
    let true_clicked = ui.radio(*value, true_label).clicked();
    if false_clicked {
        *value = false;
    }
    if true_clicked {
        *value = true;
    }
    false_clicked || true_clicked
}

pub(in crate::pages) fn small_hover_button(
    ui: &mut egui::Ui,
    label: impl Into<egui::WidgetText>,
    hover: &str,
) -> bool {
    let response = ui.small_button(label).on_hover_text(hover);
    // The hover text is also the accesskit name: an
    // icon-only glyph ("✕") alone names nothing.
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, hover));
    response.clicked()
}

/// Icon-only small button with a real name: hover text for
/// sighted users, accesskit label for screen readers. The
/// glyph alone ("✕", "❐") must never be the only name.
pub fn icon_small_button(ui: &mut egui::Ui, glyph: &str, label: &str) -> bool {
    small_hover_button(ui, glyph, label)
}

/// Normal-size accent button for "special" actions sitting
/// next to grey small buttons (merge bulk row): the small
/// grey look read as disabled even though they were live.
pub(in crate::pages) fn special_hover_button(ui: &mut egui::Ui, label: &str, hover: &str) -> bool {
    ui.button(egui::RichText::new(label).strong().color(ACCENT))
        .on_hover_text(hover)
        .clicked()
}

pub(in crate::pages) fn copy_button(ui: &mut egui::Ui, label: &str, text: &str) -> bool {
    if ui.button(label).clicked() {
        ui.ctx().copy_text(text.to_owned());
        true
    } else {
        false
    }
}

/// File-dialog shortcuts: the one-liner form of the rfd builder
/// chains that used to repeat at every Browse button.
pub fn pick_file(filter: &str, exts: &[&str]) -> Option<PathBuf> {
    rfd::FileDialog::new().add_filter(filter, exts).pick_file()
}

pub fn pick_folder() -> Option<PathBuf> {
    rfd::FileDialog::new().pick_folder()
}

/// Paths dropped onto the window this frame.
pub(in crate::pages) fn dropped_files(ui: &egui::Ui) -> Vec<PathBuf> {
    ui.ctx().input(|i| {
        if i.raw.dropped_files.is_empty() {
            return Vec::new();
        }
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .collect()
    })
}

pub(in crate::pages) fn sized_button(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    label: impl Into<egui::WidgetText>,
) -> bool {
    ui.add_sized(size, egui::Button::new(label)).clicked()
}

#[derive(Clone, Copy)]
pub enum PathPick<'a> {
    File(&'a str, &'a [&'a str]),
    Save(&'a str, &'a [&'a str]),
    Folder,
}

impl PathPick<'_> {
    pub(in crate::pages) fn run(&self) -> Option<PathBuf> {
        match self {
            PathPick::File(filter, exts) => pick_file(filter, exts),
            PathPick::Save(filter, exts) => {
                rfd::FileDialog::new().add_filter(*filter, exts).save_file()
            }
            PathPick::Folder => pick_folder(),
        }
    }
}

/// Browse button that writes the picked path into `target`;
/// true when a path was picked.
pub fn path_pick_button(
    ui: &mut egui::Ui,
    label: &str,
    target: &mut String,
    pick: PathPick,
) -> bool {
    if ui.button(label).clicked()
        && let Some(path) = pick.run()
    {
        *target = path.display().to_string();
        return true;
    }
    false
}

/// Label + path text field + browse buttons row. Returns the index
/// of the button that picked a path, for follow-up actions.
pub fn path_edit_row(
    ui: &mut egui::Ui,
    label: Option<&str>,
    text: &mut String,
    width: f32,
    buttons: &[(&str, PathPick)],
) -> Option<usize> {
    let mut picked = None;
    ui.horizontal(|ui| {
        if let Some(label) = label {
            ui.label(label);
        }
        ui.add(
            egui::TextEdit::singleline(text)
                .desired_width(width)
                .hint_text(label.unwrap_or("Path")),
        );
        for (i, (button, pick)) in buttons.iter().enumerate() {
            if path_pick_button(ui, button, text, *pick) {
                picked = Some(i);
            }
        }
    });
    picked
}

/// Removable list: each row rendered by `row`, followed by its ✕
/// button (in a top-aligned horizontal when `side_by_side`, else
/// below the row), optional separator, optional add button.
/// Returns true when anything changed.
pub fn removable_list<T>(
    ui: &mut egui::Ui,
    items: &mut Vec<T>,
    side_by_side: bool,
    separator: bool,
    add: Option<(&str, bool, impl FnOnce() -> T)>,
    mut row: impl FnMut(&mut egui::Ui, usize, &mut T) -> bool,
) -> bool {
    let mut changed = false;
    let mut remove: Option<usize> = None;
    for (i, item) in items.iter_mut().enumerate() {
        if side_by_side {
            ui.horizontal_top(|ui| {
                changed |= row(ui, i, item);
                if icon_small_button(ui, "✕", "Remove row") {
                    remove = Some(i);
                }
            });
        } else {
            changed |= row(ui, i, item);
            if icon_small_button(ui, "✕", "Remove row") {
                remove = Some(i);
            }
        }
        if separator {
            ui.separator();
        }
    }
    if let Some(i) = remove {
        items.remove(i);
        changed = true;
    }
    if let Some((label, small, make)) = add {
        let clicked = if small {
            ui.small_button(label).clicked()
        } else {
            ui.button(label).clicked()
        };
        if clicked {
            items.push(make());
            changed = true;
        }
    }
    changed
}

/// Three-column grid row: label, body, trailing cell.
pub fn grid_row(
    ui: &mut egui::Ui,
    label: impl Into<String>,
    body: impl FnOnce(&mut egui::Ui),
    trailing: impl FnOnce(&mut egui::Ui),
) {
    ui.label(label.into());
    body(ui);
    trailing(ui);
    ui.end_row();
}

/// Wide single-line text field with hint (settings form).
pub fn wide_text(ui: &mut egui::Ui, text: &mut String, hint: &str) {
    ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(hint)
            .desired_width(460.0),
    );
}

/// Grid form row: label + single-line field.
pub fn form_row(ui: &mut egui::Ui, label: &str, text: &mut String) {
    ui.label(label);
    ui.text_edit_singleline(text);
    ui.end_row();
}

pub(in crate::pages) fn cfg_line_has_issue(
    line: &cfg::CfgLine,
    analysis: &cfg::CfgLineAnalysis,
) -> bool {
    if analysis.duplicate.is_duplicate() || analysis.empty_value {
        return true;
    }
    match line {
        cfg::CfgLine::Setting { key, value, .. } => {
            cfg::cvar_info(key).is_none_or(|info| !info.warnings_for(value).is_empty())
        }
        cfg::CfgLine::Bind { .. } | cfg::CfgLine::Raw(_) => false,
    }
}

pub(in crate::pages) fn cfg_line_matches(
    line: &cfg::CfgLine,
    analysis: &cfg::CfgLineAnalysis,
    search_lower: &str,
) -> bool {
    let mut haystack: std::borrow::Cow<'_, str> = match line {
        cfg::CfgLine::Setting {
            key,
            value,
            comment,
        } => format!("{key} {value} {}", comment.as_deref().unwrap_or_default()).into(),
        cfg::CfgLine::Bind {
            key,
            command,
            comment,
        } => format!(
            "bind {key} {command} {}",
            comment.as_deref().unwrap_or_default()
        )
        .into(),
        cfg::CfgLine::Raw(text) => text.as_str().into(),
    };
    if let Some(key) = line.setting_key().or(analysis.commented_key.as_deref())
        && let Some(info) = cfg::cvar_info(key)
    {
        let haystack = haystack.to_mut();
        haystack.push(' ');
        haystack.push_str(&info.category);
        haystack.push(' ');
        haystack.push_str(&info.description);
    }
    modforge_core::util::contains_ignore_case(&haystack, search_lower)
}

pub(in crate::pages) fn cfg_numeric_step(value: &str) -> f64 {
    let value = value.trim();
    if let Some((_, decimals)) = value.split_once('.') {
        let places = decimals
            .chars()
            .take_while(char::is_ascii_digit)
            .count()
            .min(6);
        10_f64.powi(-(places as i32))
    } else {
        1.0
    }
}

pub(in crate::pages) fn cfg_format_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        let mut text = format!("{n:.6}");
        let len = text.trim_end_matches('0').trim_end_matches('.').len();
        text.truncate(len);
        text
    }
}

/// One editable attribute row: fixed label column, field fills
/// the rest, ✕ at the right edge. `row_width` is captured by
/// the caller before any rows render — computing the field
/// from `available_width()` inside the row made each row
/// wider than its parent, the scroll area grew to fit, and
/// fields expanded exponentially down the list.
pub fn attr_row(ui: &mut egui::Ui, row_width: f32, name: &str, value: &mut String) -> (bool, bool) {
    let spacing = ui.spacing().item_spacing.x;
    let field_width = (row_width - 240.0 - 28.0 - spacing * 2.0).max(80.0);
    let mut changed = false;
    let mut remove = false;
    ui.horizontal(|ui| {
        ui.add_sized([240.0, 20.0], egui::Label::new(name).truncate())
            .on_hover_text(name);
        changed = ui
            .add(
                egui::TextEdit::singleline(value)
                    .hint_text(name)
                    .desired_width(field_width),
            )
            .changed();
        remove = icon_small_button(ui, "✕", &format!("Remove {name}"));
    });
    (changed, remove)
}

/// Editable attribute rows over a `(name, value)` vec;
/// returns true when anything changed, including a row
/// removed via its ✕ (applied after the rows render). The
/// one home for the remove dance Materials/ADB/Files each
/// repeated. Row width captured once (see [`attr_row`]).
pub fn attr_rows(ui: &mut egui::Ui, attrs: &mut Vec<(String, String)>) -> bool {
    let row_width = ui.available_width();
    let mut changed = false;
    let mut remove = None;
    for (i, (name, value)) in attrs.iter_mut().enumerate() {
        let (row_changed, row_remove) = attr_row(ui, row_width, name, value);
        changed |= row_changed;
        if row_remove {
            remove = Some(i);
        }
    }
    if let Some(i) = remove {
        attrs.remove(i);
        changed = true;
    }
    changed
}

/// Empty-state load button, where the list would be: the only
/// load trigger besides Settings (startup toggle / Load now)
/// and opening a folder/file. Selecting a source never loads.
fn load_button(ui: &mut egui::Ui, text: &str) -> bool {
    let mut clicked = false;
    ui.vertical_centered(|ui| {
        ui.add_space(24.0);
        clicked = primary_button_sized(ui, text, egui::vec2(280.0, 36.0)).clicked();
    });
    clicked
}

/// The one not-loaded prompt for every Browser kind and the
/// Mods page: Load button, explanatory note UNDER it.
/// (Items/Mods used to put the note over the button, file
/// kinds under it, Localization had none.)
pub fn load_prompt(ui: &mut egui::Ui, button: &str, note: &str) -> bool {
    let clicked = load_button(ui, button);
    muted_label(ui, note);
    clicked
}

#[cfg(test)]
mod pure_logic_tests;

/// Text-mode buffer for a typed editor (Item/Storm/ADB/
/// Materials/raw XML/Config): the text being edited, the
/// live parse error when it does not parse back into the
/// model, and lossy-shape warnings when it does. One
/// owner at a time — while a buffer exists the form is
/// hidden and the model holds the last valid parse, so
/// typed and text dirty state can never race.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextBuffer {
    pub text: String,
    pub error: Option<String>,
    pub warnings: Vec<String>,
}

impl TextBuffer {
    pub const fn new(text: String) -> Self {
        TextBuffer {
            text,
            error: None,
            warnings: Vec::new(),
        }
    }
}

/// Form | Text segmented toggle at the top of an editor.
/// Returns the clicked mode (`true` = Text) when it
/// differs from the current one; the caller owns the
/// switch (serialize on the way in, parse + block on
/// error on the way out).
pub fn form_text_toggle(
    ui: &mut egui::Ui,
    text_mode: bool,
    form_label: &str,
    text_label: &str,
) -> Option<bool> {
    let mut clicked = None;
    ui.horizontal(|ui| {
        if ui.selectable_label(!text_mode, form_label).clicked() && text_mode {
            clicked = Some(false);
        }
        if ui.selectable_label(text_mode, text_label).clicked() && !text_mode {
            clicked = Some(true);
        }
    });
    clicked
}

/// The shared text-mode editor: monospace code editor
/// (same shape as Scripts/merge manual editor), error in
/// red and lossy warnings in amber directly under it.
/// Returns true when the text changed this frame; the
/// caller re-parses and updates `buffer.error/warnings`.
/// The editor scrolls with the page/detail scroll — no
/// nested vertical scroll trap; long lines extend and
/// the detail column clips/scrolls as elsewhere.
pub fn text_buffer_ui(
    ui: &mut egui::Ui,
    buffer: &mut TextBuffer,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    rows: usize,
    // Accessible name: the buffer has no visible label of
    // its own (the card/page title names it visually).
    name: &str,
) -> bool {
    let resp = ui
        .add(
            egui::TextEdit::multiline(&mut buffer.text)
                .id_salt(id_salt)
                .code_editor()
                .desired_rows(rows)
                .desired_width(f32::INFINITY),
        )
        .accessible_name(name.to_owned());
    if let Some(error) = &buffer.error {
        ui.label(egui::RichText::new(error).color(DANGER).size(12.0));
    }
    for warning in &buffer.warnings {
        ui.label(egui::RichText::new(warning).color(WARNING).size(12.0));
    }
    resp.changed()
}
