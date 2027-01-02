//! merge page.

use super::{
    card, cfg_badge, cumulative_offsets, filled_frame, flattened_rows, generate_mod_id,
    icon_small_button, muted_label, muted_small, page_header, pick_folder, primary_button,
    small_hover_button, special_hover_button, vscroll, App, GameRunningGate, JobMsg,
    MergeDiffCache, MergeJobKind, MergeJobState, MergePlanCache, MergePlanKind, ModData, Modal,
    Page, PathBuf, PendingMergeExport, ACCENT, CFG_RED, DANGER, MUTED, SUCCESS, TEXT, TITLEBAR,
    WARNING,
};
use modforge_core::mod_merge::{
    self as mm, AdbChange, AdbEntryStatus, Choice, ConflictKind, LooseStrategy, MergeMeta,
};

fn mod_title(m: &ModData) -> String {
    m.title().to_owned()
}

/// Readable fixed column width for a side that actually
/// changed something. Columns never divide the available
/// width (that squished 3+ mods into unreadable slivers);
/// overflow goes to horizontal scrolling instead.
const ADB_COL_W: f32 = 320.0;
/// Narrow column for a side identical to vanilla in every
/// entry of the file: header + "= vanilla" is all it shows.
const ADB_COL_NARROW_W: f32 = 168.0;
const ADB_COL_GAP: f32 = 10.0;

/// One column of the `.adb` side-by-side view: one mod.
/// There is no vanilla column — each mod's tokens are
/// coloured against vanilla instead (grey unchanged, green
/// added, red deleted, blue changed), which says the same
/// thing in less space. A mod that does not ship the file
/// at all gets no column.
struct AdbColumn {
    mod_index: usize,
    width: f32,
}

fn adb_columns(diff: &mm::AdbFileDiff, label_count: usize) -> Vec<AdbColumn> {
    let mut columns = Vec::new();
    for mi in 0..label_count {
        let mut present = false;
        let mut changed = false;
        for entry in &diff.entries {
            for side in &entry.sides {
                if side.mod_index == mi {
                    present = true;
                    changed |= side.change != AdbChange::Unchanged;
                }
            }
        }
        if present {
            columns.push(AdbColumn {
                mod_index: mi,
                width: if changed { ADB_COL_W } else { ADB_COL_NARROW_W },
            });
        }
    }
    columns
}

/// Wrapped lines `text` needs in `width` at roughly
/// `char_w` px per char (proportional text estimate; token
/// summaries use exact galley layout instead).
fn adb_wrapped_lines(text: &str, width: f32, char_w: f32) -> usize {
    adb_wrapped_lines_chars(text.chars().count(), width, char_w)
}

/// Same estimate from a char count, so height estimates do
/// not `format!` the line they are only measuring.
fn adb_wrapped_lines_chars(chars: usize, width: f32, char_w: f32) -> usize {
    let chars_per_line = ((width / char_w).floor().max(8.0)) as usize;
    chars.max(1).div_ceil(chars_per_line)
}

/// Short absence note for a mod column with no side.
/// Absence is not a deletion (older base); the merged file
/// keeps the entry, so one line is all it earns.
fn adb_absent_note(label: &str) -> String {
    format!("\u{2715} absent in {label}")
}

/// Row height estimate for virtualization offsets: title +
/// tallest column cell + separator. Token summaries use
/// exact galley height via `token_height` (same layout job
/// the cell renders); headers/notes are estimated with
/// slack. Visible rows render at natural height, so an
/// estimate error only shifts spacers, never clips.
fn adb_entry_height(
    entry: &mm::AdbEntryDiff,
    columns: &[AdbColumn],
    labels: &[String],
    token_height: &mut impl FnMut(Option<&str>, &mm::AdbSide, f32) -> f32,
) -> f32 {
    const SPACING: f32 = 8.0; // style item_spacing.y
    const HEADER_LINE: f32 = 22.0;
    const NOTE_LINE: f32 = 19.0;
    let total_width: f32 = columns.iter().map(|c| c.width).sum::<f32>()
        + ADB_COL_GAP * columns.len().saturating_sub(1) as f32;
    let mut tallest = 0.0f32;
    for column in columns {
        let inner = column.width - 16.0;
        // Frame inner margin (6 top + 6 bottom).
        let mut cell = 12.0;
        {
            let mi = column.mod_index;
            let label = labels.get(mi).map_or("?", String::as_str);
            let side = entry.sides.iter().find(|side| side.mod_index == mi);
            let badge = side.map_or("", |side| side.change.name());
            let header_lines = adb_wrapped_lines_chars(
                label.chars().count() + 1 + badge.chars().count(),
                inner,
                7.5,
            )
            .max(1);
            cell += header_lines as f32 * HEADER_LINE + SPACING;
            match side {
                None => {
                    // "✕ absent in {label}" without formatting it.
                    cell += adb_wrapped_lines_chars(
                        "✕ absent in ".chars().count() + label.chars().count(),
                        inner,
                        6.8,
                    ) as f32
                        * NOTE_LINE;
                }
                Some(side) => {
                    // Keep radio.
                    cell += 22.0 + SPACING;
                    cell += match side.change {
                        AdbChange::Unchanged => NOTE_LINE,
                        _ => token_height(entry.vanilla.as_deref(), side, column.width),
                    };
                }
            }
        }
        tallest = tallest.max(cell);
    }
    let title_lines = adb_wrapped_lines(&entry.title, (total_width - 120.0).max(120.0), 8.4);
    let title = title_lines as f32 * HEADER_LINE;
    // Title + spacing + cells + separator + slack.
    (title + SPACING + tallest + 17.0 + 6.0).max(118.0)
}

/// Height estimate for one non-.adb conflict hunk (loose
/// files included) for flattened virtualization: header +
/// strategy/custom rows + one framed row per candidate,
/// wrapped at `width`. Visible hunks render at natural
/// height, so an estimate error only shifts spacers.
fn conflict_hunk_height(
    c: &mm::Conflict,
    labels: &[String],
    width: f32,
    collapsed: bool,
    editor_open: bool,
    bundle_note: bool,
) -> f32 {
    let inner = (width - 36.0).max(120.0);
    let header_chars = c.kind().name().chars().count()
        + 1
        + c.title.chars().count()
        + 1
        + c.context.chars().count();
    let mut h = 16.0 + adb_wrapped_lines_chars(header_chars, inner, 7.5) as f32 * 22.0;
    if collapsed {
        return h + 12.0;
    }
    if editor_open {
        h += 190.0;
    }
    if bundle_note {
        // "Defaulted by the bundle pick…" line.
        h += 20.0;
    }
    if c.kind() == ConflictKind::DuplicateId {
        // Keep-both radio + muted line + manual-editor button.
        h += 68.0;
    }
    if c.kind() == ConflictKind::File {
        h += 52.0;
    }
    for cand in &c.candidates {
        let who = labels.get(cand.mod_index).map_or("?", String::as_str);
        let line_chars =
            "Keep + : ".chars().count() + who.chars().count() + cand.value.chars().count();
        h += 10.0 + adb_wrapped_lines_chars(line_chars, inner - 16.0, 7.9) as f32 * 20.0;
    }
    if c.editable {
        h += 30.0;
    }
    h + 12.0
}

/// Height estimate for one pak-merge conflict (key line +
/// wrapped candidate row) for flattened virtualization.
fn pak_conflict_height(display: &str, candidates: usize, width: f32) -> f32 {
    let inner = width.max(120.0);
    24.0 + adb_wrapped_lines(display, inner, 7.9) as f32 * 20.0
        + (candidates as f32 * 170.0 / inner).ceil().max(1.0) * 26.0
}

/// Text-like pak entries get the manual merged-result
/// editor; binary entries have no text seed to edit.
fn pak_entry_text_like(display: &str) -> bool {
    let lower = display.to_ascii_lowercase();
    [".xml", ".lua", ".adb", ".cfg", ".txt", ".ini", ".json"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// Extra height for the pak editor row: one button row
/// closed, editor + start-from row open.
fn pak_editor_height(display: &str, open: bool) -> f32 {
    if !pak_entry_text_like(display) {
        0.0
    } else if open {
        262.0
    } else {
        30.0
    }
}

/// How one token segment compares to vanilla.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AdbTokenKind {
    /// Identical to vanilla: grey.
    Same,
    /// Not in vanilla: green.
    Added,
    /// In vanilla, gone in this mod: red, struck through.
    /// The deleted content itself is shown, in place.
    Deleted,
    /// Same key, different value: blue, shown old\u{2192}new.
    Changed,
}

/// Diff key of a token: `Tags=x` \u{2192} `Tags`,
/// `proc:Move(a=1)` \u{2192} `proc:Move`, `blend ExitTime=0
/// \u{2026}` \u{2192} `blend`, a bare animation name is its
/// own key. Deleted/added tokens sharing a key in the same
/// gap are one changed value, not a delete plus an add.
fn adb_token_key(token: &str) -> &str {
    let head = token.split([' ', '(']).next().unwrap_or(token);
    head.split('=').next().unwrap_or(head)
}

/// Split a changed token pair into grey common prefix/suffix
/// around a blue old\u{2192}new middle, so only the value
/// that actually changed stands out.
fn adb_changed_segments(old: &str, new: &str) -> Vec<(String, AdbTokenKind)> {
    let old_chars: Vec<char> = old.chars().collect();
    let new_chars: Vec<char> = new.chars().collect();
    let mut prefix = 0;
    while prefix < old_chars.len().min(new_chars.len()) && old_chars[prefix] == new_chars[prefix] {
        prefix += 1;
    }
    // Backtrack the prefix to just after the last '=' in
    // the current value, so Duration=0.3\u{2192}0 colours
    // the whole value, not ".3\u{2192}".
    if let Some(eq) = old_chars[..prefix].iter().rposition(|c| *c == '=') {
        let sep = old_chars[..prefix]
            .iter()
            .rposition(|c| matches!(c, ' ' | ',' | '('))
            .map_or(0, |i| i + 1);
        if eq >= sep && prefix > eq + 1 {
            prefix = eq + 1;
        }
    }
    let mut suffix = 0;
    while suffix < (old_chars.len() - prefix).min(new_chars.len() - prefix)
        && old_chars[old_chars.len() - 1 - suffix] == new_chars[new_chars.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let take = |chars: &[char]| chars.iter().collect::<String>();
    let old_mid = take(&old_chars[prefix..old_chars.len() - suffix]);
    let new_mid = take(&new_chars[prefix..new_chars.len() - suffix]);
    let middle = match (old_mid.is_empty(), new_mid.is_empty()) {
        (false, false) => format!("{old_mid}\u{2192}{new_mid}"),
        (true, false) => new_mid,
        (false, true) => format!("{old_mid}\u{2192}"),
        (true, true) => String::new(),
    };
    let mut out = Vec::new();
    if prefix > 0 {
        out.push((take(&new_chars[..prefix]), AdbTokenKind::Same));
    }
    if !middle.is_empty() {
        out.push((middle, AdbTokenKind::Changed));
    }
    if suffix > 0 {
        out.push((
            take(&new_chars[new_chars.len() - suffix..]),
            AdbTokenKind::Same,
        ));
    }
    out
}

/// Token-level diff of one mod side against vanilla, as
/// coloured segments in display order: unchanged grey,
/// added green, deleted red (vanilla content, in place),
/// changed blue. Sequence-aligned (LCS), so repeated tokens
/// (the many identical `blend \u{2026}`) match in order and
/// a deletion lands where it was removed from.
fn adb_diff_segments(
    vanilla: Option<&str>,
    summary: &str,
    change: AdbChange,
) -> Vec<Vec<(String, AdbTokenKind)>> {
    fn tokens(text: &str) -> Vec<&str> {
        if text.is_empty() {
            Vec::new()
        } else {
            text.split(" \u{b7} ").collect()
        }
    }
    if change == AdbChange::Removed {
        // Show what was deleted: the vanilla tokens, red.
        let gone = vanilla.unwrap_or(summary);
        return tokens(gone)
            .into_iter()
            .map(|t| vec![(t.to_owned(), AdbTokenKind::Deleted)])
            .collect();
    }
    let Some(vanilla) = vanilla else {
        // No vanilla base: added entries are all green,
        // anything else has nothing to diff against (grey).
        let kind = if change == AdbChange::Added {
            AdbTokenKind::Added
        } else {
            AdbTokenKind::Same
        };
        return tokens(summary)
            .into_iter()
            .map(|t| vec![(t.to_owned(), kind)])
            .collect();
    };
    let old = tokens(vanilla);
    let new = tokens(summary);
    // LCS lengths; summaries are capped token lists, so the
    // quadratic table stays tiny.
    let mut lcs = vec![vec![0usize; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            lcs[i][j] = if old[i] == new[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    // One gap between matched tokens: pair deleted/added by
    // key into changed values, the rest are pure
    // deletions (red, first) and additions (green).
    fn flush_gap(out: &mut Vec<Vec<(String, AdbTokenKind)>>, deleted: &[&str], added: &[&str]) {
        let mut paired = vec![false; deleted.len()];
        let mut changed: Vec<Option<usize>> = vec![None; added.len()];
        for (ai, token) in added.iter().enumerate() {
            if let Some(di) = deleted
                .iter()
                .enumerate()
                .find(|(di, gone)| !paired[*di] && adb_token_key(gone) == adb_token_key(token))
                .map(|(di, _)| di)
            {
                paired[di] = true;
                changed[ai] = Some(di);
            }
        }
        for (di, gone) in deleted.iter().enumerate() {
            if !paired[di] {
                out.push(vec![((*gone).to_owned(), AdbTokenKind::Deleted)]);
            }
        }
        for (ai, token) in added.iter().enumerate() {
            match changed[ai] {
                Some(di) => out.push(adb_changed_segments(deleted[di], token)),
                None => out.push(vec![((*token).to_owned(), AdbTokenKind::Added)]),
            }
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    let (mut deleted, mut added) = (Vec::new(), Vec::new());
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            flush_gap(&mut out, &deleted, &added);
            deleted.clear();
            added.clear();
            out.push(vec![(new[j].to_owned(), AdbTokenKind::Same)]);
            i += 1;
            j += 1;
        } else if lcs[i + 1][j] >= lcs[i][j + 1] {
            deleted.push(old[i]);
            i += 1;
        } else {
            added.push(new[j]);
            j += 1;
        }
    }
    deleted.extend(&old[i..]);
    added.extend(&new[j..]);
    flush_gap(&mut out, &deleted, &added);
    out
}

/// Insert zero-width break opportunities into words longer
/// than ~40 chars, so wrapping breaks at token/word
/// boundaries and only splits a word when it is really
/// long (a GUID, a long path).
fn adb_wrap_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = 0usize;
    for ch in text.chars() {
        out.push(ch);
        if ch.is_whitespace() {
            run = 0;
        } else if matches!(ch, '(' | ',') {
            // Natural break points inside proc tokens.
            out.push('\u{200b}');
            run = 0;
        } else {
            run += 1;
            if run >= 40 {
                out.push('\u{200b}');
                run = 0;
            }
        }
    }
    out
}

/// One mod side as a wrapping text job, tokens coloured
/// against vanilla (see [`adb_diff_segments`]). Wraps at
/// token/word boundaries; only >40-char words break inside.
fn adb_token_job(vanilla: Option<&str>, side: &mm::AdbSide, width: f32) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let font = egui::FontId::monospace(13.0);
    let mut job = LayoutJob::default();
    job.wrap.max_width = (width - 20.0).max(60.0);
    job.wrap.break_anywhere = false;
    for (n, token) in adb_diff_segments(vanilla, &side.summary, side.change)
        .iter()
        .enumerate()
    {
        if n > 0 {
            job.append(" \u{b7} ", 0.0, TextFormat::simple(font.clone(), MUTED));
        }
        for (text, kind) in token {
            let color = match kind {
                AdbTokenKind::Same => MUTED,
                AdbTokenKind::Added => SUCCESS,
                AdbTokenKind::Deleted => CFG_RED,
                AdbTokenKind::Changed => ACCENT,
            };
            let mut format = TextFormat::simple(font.clone(), color);
            if *kind == AdbTokenKind::Deleted {
                format.strikethrough = egui::Stroke::new(1.0, CFG_RED);
            }
            job.append(&adb_wrap_breaks(text), 0.0, format);
        }
    }
    job
}

/// Merge-overlap cache inputs: titles hash, plus the
/// selected (title, folder) pairs on a cache miss only.
type OverlapInputs = Option<(u64, Option<Vec<(String, String)>>)>;
struct ModRow<'a> {
    index: usize,
    id: &'a str,
    title: &'a str,
    /// On-disk folder name (conflict-scan labels disambiguate
    /// duplicate titles with it); the id when not from disk.
    folder: &'a str,
    items: usize,
    config: usize,
    text: usize,
    icons: usize,
    /// All-kinds file inventory (scripts/adb/textures/…):
    /// a Lua/.adb-only mod shows its content here even
    /// with empty parsed pools.
    content: modforge_core::inventory::ModContentCounts,
    metadata: bool,
    /// Load warnings (invalid manifest, unreadable pak…):
    /// badged on the row so a folder candidate that loaded
    /// with problems is visible before Analyze repeats
    /// them in the plan warnings.
    warnings: usize,
}

/// Tick/untick one mod in the ordered merge selection:
/// ticking appends (last in merge order), unticking removes
/// without disturbing the rest. Ticking twice never dupes.
fn toggle_merge_selection(sel: &mut Vec<String>, id: &str, on: bool) {
    if on {
        if !sel.iter().any(|x| x == id) {
            sel.push(id.to_owned());
        }
    } else {
        sel.retain(|x| x != id);
    }
}

/// Move one selected mod one step in merge order (`delta`
/// -1 = earlier, +1 = later). False at the ends / unknown
/// id: the caller leaves the plan alone then. A real move
/// changes `selected_mod_ids`, which invalidates the plan.
fn move_merge_selection(sel: &mut [String], id: &str, delta: isize) -> bool {
    let Some(pos) = sel.iter().position(|x| x == id) else {
        return false;
    };
    let Some(target) = pos.checked_add_signed(delta).filter(|t| *t < sel.len()) else {
        return false;
    };
    sel.swap(pos, target);
    true
}

/// ↑/↓ enablement for one merge row: `None` hides the
/// buttons. `pos` is the pre-click snapshot, so unticking
/// the only selected mod arrives as `(Some(0), false, 0)` —
/// gating on the live `on` (and comparing `pos + 1`, never
/// `sel_len - 1`) keeps that frame from underflowing.
fn merge_reorder_buttons(pos: Option<usize>, on: bool, sel_len: usize) -> Option<(bool, bool)> {
    let pos = pos.filter(|_| on)?;
    Some((pos > 0, pos + 1 < sel_len))
}

/// A–Z preset: order the selection by mod title (then id,
/// so equal titles stay deterministic). Ids with no row
/// (vanished mods) sort last by id instead of dropping.
fn sort_merge_selection(sel: &mut [String], rows: &[ModRow<'_>]) {
    // Cached key: no lowercase title per comparison.
    sel.sort_by_cached_key(|id| {
        rows.iter()
            .find(|r| r.id == id.as_str())
            .map(|r| (0, r.title.to_lowercase(), id.clone()))
            .unwrap_or_else(|| (1, String::new(), id.clone()))
    });
}

/// Is a Conflict Checker group label one of the selected
/// mods? Labels are `[Local] <name>` / `[Workshop] <name>`,
/// with ` {<folder>}` appended when two scanned mods share a
/// name (core `conflicts::scan`). Match exactly: the old
/// `label.ends_with(title)` counted an unselected
/// "Fast Combat" as selected "Combat", and never counted a
/// selected duplicate-title mod (its label ends with the
/// folder). `selected` is (title, folder) per mod; the
/// folder is also a name candidate (a manifest-less mod is
/// labelled by folder, titled by id here).
fn conflict_label_is_selected(label: &str, selected: &[(&str, &str)]) -> bool {
    let name = label
        .strip_prefix("[Local] ")
        .or_else(|| label.strip_prefix("[Workshop] "))
        .unwrap_or(label);
    selected.iter().any(|&(title, folder)| {
        [title, folder].iter().any(|&candidate| {
            name == candidate
                || name
                    .strip_prefix(candidate)
                    .and_then(|rest| rest.strip_prefix(" {"))
                    .and_then(|rest| rest.strip_suffix('}'))
                    == Some(folder)
        })
    })
}

/// One selectable row per loaded mod (the base game
/// itself excluded), borrowing id/title/folder.
fn merge_mod_rows(mods: &[ModData]) -> Vec<ModRow<'_>> {
    mods.iter()
        .enumerate()
        .filter(|(_, m)| !m.id.is_empty() && m.id != "kdc2")
        .map(|(index, m)| ModRow {
            index,
            id: &m.id,
            title: m.title(),
            folder: m
                .source_folder
                .as_deref()
                .and_then(|f| f.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or(&m.id),
            items: m.items.len(),
            config: m.config.len(),
            text: m.localizations.values().map(indexmap::IndexMap::len).sum(),
            icons: m.icons().len(),
            content: m.content,
            metadata: m.is_metadata(),
            warnings: m.load_warnings.len(),
        })
        .collect()
}

/// Drop selected ids whose mods disappeared (rescan/delete).
fn prune_merge_selection(sel: &mut Vec<String>, rows: &[ModRow<'_>]) {
    let row_ids: std::collections::HashSet<&str> = rows.iter().map(|r| r.id).collect();
    sel.retain(|id| row_ids.contains(id.as_str()));
}

/// Position of each selected id in merge order, keyed by
/// the rows' borrowed ids so the row closures can mutate
/// the selection (badges catch up next frame).
fn merge_selection_positions<'a>(
    rows: &[ModRow<'a>],
    sel: &[String],
) -> std::collections::HashMap<&'a str, usize> {
    let pos_by_id: std::collections::HashMap<&str, usize> = sel
        .iter()
        .enumerate()
        .map(|(pos, id)| (id.as_str(), pos))
        .collect();
    rows.iter()
        .filter_map(|row| pos_by_id.get(row.id).map(|&pos| (row.id, pos)))
        .collect()
}

/// "1 · Pick mods" header row (All / None / A–Z /
/// mod_order.txt presets, selected count) plus the
/// merge-order hint. Returns true when the mod_order
/// preset was clicked (installed mode only: folder
/// sources have no game load order); the caller reads
/// the file and applies it, rows borrow the pool here.
fn merge_pick_mods_header(
    ui: &mut egui::Ui,
    rows: &[ModRow<'_>],
    mod_sel: &mut Vec<String>,
    mod_order_label: Option<(&str, &str)>,
) -> bool {
    let mut preset_clicked = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("1 · Pick mods").strong().color(ACCENT));
        if small_hover_button(ui, "All", "Select every loaded mod") {
            *mod_sel = rows.iter().map(|r| r.id.to_owned()).collect();
        }
        if small_hover_button(ui, "None", "Clear the selection") {
            mod_sel.clear();
        }
        if small_hover_button(
            ui,
            "A–Z",
            "Order the selection alphabetically by mod name (merge order preset)",
        ) {
            sort_merge_selection(mod_sel, rows);
        }
        if let Some((label, hover)) = mod_order_label
            && small_hover_button(ui, label, hover)
        {
            preset_clicked = true;
        }
        cfg_badge(ui, &format!("{} selected", mod_sel.len()), MUTED);
    });
    muted_small(
        ui,
        "Merge order is the tick order, numbered below — later mods win under \
         whatever and in conflict defaults. Use ↑/↓ to reorder; reordering \
         invalidates the analysis.",
    );
    preset_clicked
}

/// Read the game's `mod_order.txt` and reorder the ticked
/// selection to it (see core `mod_order_preset` for the
/// semantics). Pure given the inputs: messages come back
/// as (is_warning, text) for the caller to toast once the
/// pool borrow ends. Errors name the exact path; a
/// missing file is not an error in the game (alphabetical
/// order, everything enabled), just nothing to preset.
fn apply_mod_order_preset(
    game_dir: &str,
    rows: &[(String, String)],
    mod_sel: &mut Vec<String>,
) -> Vec<(bool, String)> {
    if game_dir.trim().is_empty() {
        return vec![(
            true,
            "No game directory set — cannot find mod_order.txt.".to_owned(),
        )];
    }
    let path = super::mods_dir(game_dir).join("mod_order.txt");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return vec![(
                true,
                format!(
                    "No mod_order.txt at {} — the game loads alphabetically, \
                     nothing to preset.",
                    path.display()
                ),
            )];
        }
        Err(e) => {
            return vec![(true, format!("Cannot read {}: {e}", path.display()))];
        }
    };
    let parsed = modforge_core::mods::parse_mod_order(&text);
    let preset = modforge_core::mods::mod_order_preset(mod_sel, rows, &parsed);
    *mod_sel = preset.order;
    let mut messages = vec![(
        false,
        format!(
            "{} ticked mod(s) ordered by mod_order.txt ({} selected).",
            preset.listed,
            mod_sel.len()
        ),
    )];
    messages.extend(preset.warnings.into_iter().map(|w| (true, w)));
    messages
}

/// Scrollable tick list of mergeable mods: order badge,
/// checkbox, reorder buttons, counts, Edit. Returns
/// (mod to open in the editor, reorder request) for the
/// caller to apply.
fn merge_mod_row_list(
    ui: &mut egui::Ui,
    rows: &[ModRow<'_>],
    sel_pos: &std::collections::HashMap<&str, usize>,
    mod_sel: &mut Vec<String>,
    show_edit: bool,
) -> (Option<usize>, Option<(String, isize)>) {
    let mut open_mod: Option<usize> = None;
    let mut reorder: Option<(String, isize)> = None;
    vscroll("merge_mod_rows", 210.0).show(ui, |ui| {
        for row in rows {
            filled_frame(TITLEBAR, 6.0, (8, 4)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    let pos = sel_pos.get(row.id).copied();
                    if let Some(pos) = pos {
                        cfg_badge(ui, &format!("#{}", pos + 1), ACCENT);
                    }
                    let mut on = pos.is_some();
                    if ui
                        .checkbox(&mut on, egui::RichText::new(row.title).strong())
                        .changed()
                    {
                        toggle_merge_selection(mod_sel, row.id, on);
                    }
                    if let Some((can_up, can_down)) = merge_reorder_buttons(pos, on, mod_sel.len())
                    {
                        if ui
                            .add_enabled(can_up, egui::Button::new("↑").small())
                            .on_hover_text("Earlier in merge order")
                            .clicked()
                        {
                            reorder = Some((row.id.to_owned(), -1));
                        }
                        if ui
                            .add_enabled(can_down, egui::Button::new("↓").small())
                            .on_hover_text("Later in merge order (wins under whatever)")
                            .clicked()
                        {
                            reorder = Some((row.id.to_owned(), 1));
                        }
                    }
                    muted_small(ui, row.id.to_owned());
                    for (n, label) in [
                        (row.items, "items"),
                        (row.config, "config"),
                        (row.text, "text"),
                        (row.icons, "icons"),
                    ] {
                        if n > 0 {
                            cfg_badge(ui, &format!("{n} {label}"), MUTED);
                        }
                    }
                    // Inventory kinds the pools don't show:
                    // scripts/adb/materials/entities/
                    // textures/audio/xml/other files.
                    for (n, label) in row.content.nonzero() {
                        if !matches!(label, "table files" | "localization files" | "icons") {
                            cfg_badge(ui, &format!("{n} {label}"), MUTED);
                        }
                    }
                    if row.metadata {
                        cfg_badge(ui, "not loaded", MUTED);
                    }
                    if row.warnings > 0 {
                        cfg_badge(ui, &format!("⚠ {} load warning(s)", row.warnings), WARNING);
                    }
                    // Folder-source mods are not installed:
                    // no editor (exporting one would install
                    // it), they only merge.
                    if show_edit && small_hover_button(ui, "Edit", "Open this mod in the editor") {
                        open_mod = Some(row.index);
                    }
                });
            });
            ui.add_space(2.0);
        }
    });
    (open_mod, reorder)
}

/// Overlap-cache inputs from the borrowed rows, owned so
/// the rows borrow ends before the caller's `self` calls.
/// `None` without a Conflict Checker report; the selected
/// (title, folder) pairs are built only on a cache miss,
/// the per-frame path is just the hash. `sel_pos` lags a
/// tick by one frame in the hash; the selection compare
/// still forces a recount then, and the hash settles next
/// frame.
fn merge_overlap_inputs(
    has_report: bool,
    report_gen: u64,
    overlap_cache: Option<&(u64, Vec<String>, u64, usize, usize)>,
    rows: &[ModRow<'_>],
    sel_pos: &std::collections::HashMap<&str, usize>,
    mod_sel: &[String],
) -> OverlapInputs {
    has_report.then(|| {
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for row in rows {
            if sel_pos.contains_key(row.id) {
                row.id.hash(&mut hasher);
                row.title.hash(&mut hasher);
                row.folder.hash(&mut hasher);
            }
        }
        let titles_hash = hasher.finish();
        let cache_hit = overlap_cache.is_some_and(|(cached_gen, sel, hash, _, _)| {
            *cached_gen == report_gen && *sel == mod_sel && *hash == titles_hash
        });
        let selected = (!cache_hit).then(|| {
            let by_id: std::collections::HashMap<&str, &ModRow<'_>> =
                rows.iter().map(|r| (r.id, r)).collect();
            mod_sel
                .iter()
                .filter_map(|id| {
                    by_id
                        .get(id.as_str())
                        .map(|r| (r.title.to_owned(), r.folder.to_owned()))
                })
                .collect()
        });
        (titles_hash, selected)
    })
}

impl App {
    pub(crate) fn merge_add_sources(&mut self, files: Vec<PathBuf>) {
        for f in files {
            if !self.merge.sources.contains(&f) {
                self.merge.sources.push(f);
            }
        }
        self.merge.plan = None;
        self.merge.choices.clear();
        self.merge.pak_offsets = None;
        self.merge.pak_unresolved = None;
    }

    fn merge_mods_section(&mut self, ui: &mut egui::Ui) {
        card(ui, "Merge mods", |ui| self.merge_mods_body(ui));
    }

    /// The active merge pool: installed mods, or the
    /// folder-source scan's candidates. The same modid
    /// can exist in both; the mode decides which one a
    /// selection id means.
    fn merge_pool(&self) -> &[ModData] {
        if self.merge.folder_mode {
            self.merge
                .folder_scan
                .as_ref()
                .map_or(&[], |scan| scan.mods.as_slice())
        } else {
            self.forge.as_ref().map_or(&[], |f| f.mods.as_slice())
        }
    }

    /// Clones of the pool mods for `ids`, in order;
    /// `None` when one is no longer in the pool.
    fn merge_pool_clones(&self, ids: &[String]) -> Option<Vec<ModData>> {
        let pool = self.merge_pool();
        let clones: Vec<ModData> = ids
            .iter()
            .filter_map(|id| pool.iter().find(|m| &m.id == id).cloned())
            .collect();
        (clones.len() == ids.len()).then_some(clones)
    }

    /// Selected ids in explicit merge order, dropping any
    /// that are no longer in the pool. This order is what
    /// analyze/build (and therefore *whatever*) resolve in.
    fn selected_mod_ids(&self) -> Vec<String> {
        let loaded: std::collections::HashSet<&str> =
            self.merge_pool().iter().map(|m| m.id.as_str()).collect();
        let sel = if self.merge.folder_mode {
            &self.merge.folder_sel
        } else {
            &self.merge.mod_sel
        };
        sel.iter()
            .filter(|id| loaded.contains(id.as_str()))
            .cloned()
            .collect()
    }

    /// Explicit folder-source scan on a worker (metadata
    /// load + pak inventories, like the mods scan).
    /// Picking a folder or editing masks never scans on
    /// its own — no autoload.
    fn merge_folder_scan_run(&mut self) {
        let root = self.merge.folder_root.trim().to_owned();
        if root.is_empty() {
            self.warn("Pick the folder that contains the unzipped mod folders first.".into());
            return;
        }
        let masks = self.merge.folder_masks.clone();
        self.spawn_job("ui_loading", move |tx| {
            let result =
                mm::scan_folder_source(std::path::Path::new(&root), &mm::parse_masks(&masks))
                    .map(Box::new);
            let _ = tx.send(JobMsg::MergeFolderScanned {
                root,
                masks,
                result,
            });
        });
    }

    pub(crate) fn on_merge_folder_scanned(
        &mut self,
        root: &str,
        masks: &str,
        result: Result<Box<mm::FolderSourceScan>, modforge_core::error::Error>,
    ) {
        // Fields moved on while scanning: the result is
        // for text that is no longer there.
        if root != self.merge.folder_root.trim() || masks != self.merge.folder_masks {
            self.warn(
                "Folder scan discarded: the source folder or masks changed while it ran. Scan again."
                    .into(),
            );
            return;
        }
        match result {
            Ok(scan) => {
                let (mods, skipped) = (scan.mods.len(), scan.skipped.len());
                // Select-all-except: every candidate ticked
                // in folder order; untick the exceptions.
                self.merge.folder_sel = scan.mods.iter().map(|m| m.id.clone()).collect();
                self.merge.folder_scan = Some(*scan);
                self.merge_mods_reset_plan();
                self.clear_mod_choices();
                self.merge.mod_custom.clear();
                self.merge.pak_summary = None;
                self.success(format!(
                    "Folder scan: {mods} mod folder(s) ready to merge, {skipped} skipped (listed with reasons below). Nothing was installed."
                ));
            }
            Err(error) => self.error(error.to_string()),
        }
    }

    /// Pick a conflict winner; bump the choices generation
    /// when the picked-key set grows or a pick changes
    /// value (a bundle base switch re-derives defaults),
    /// but not on custom-value keystrokes, so typing does
    /// not invalidate the unresolved/shown caches.
    fn set_mod_choice(&mut self, key: mm::ConflictKey, choice: Choice) {
        let typing = matches!(choice, Choice::Custom(_))
            && matches!(self.merge.mod_choices.get(&key), Some(Choice::Custom(_)));
        let bundle_key = matches!(
            key,
            mm::ConflictKey::BundleBase(_)
                | mm::ConflictKey::BundleTake(_)
                | mm::ConflictKey::BundlePart(..)
                | mm::ConflictKey::BundleDefault
        );
        let differs = self
            .merge
            .mod_choices
            .get(&key)
            .is_none_or(|old| *old != choice);
        let changed = !typing && differs;
        if differs {
            // Validation keying counts keystrokes too.
            self.merge.choices_rev = self.merge.choices_rev.wrapping_add(1);
        }
        self.merge.mod_choices.insert(key, choice);
        if changed {
            self.merge.choices_gen = self.merge.choices_gen.wrapping_add(1);
            if bundle_key {
                // Bundle defaults add/remove note lines in
                // conflict hunks: offset cache must rebuild.
                self.merge.ui_gen = self.merge.ui_gen.wrapping_add(1);
            }
        }
    }
    fn remove_mod_choice(&mut self, key: &mm::ConflictKey) {
        if self.merge.mod_choices.remove(key).is_some() {
            self.merge.choices_gen = self.merge.choices_gen.wrapping_add(1);
            self.merge.choices_rev = self.merge.choices_rev.wrapping_add(1);
            if matches!(
                key,
                mm::ConflictKey::BundleBase(_)
                    | mm::ConflictKey::BundleTake(_)
                    | mm::ConflictKey::BundlePart(..)
                    | mm::ConflictKey::BundleDefault
            ) {
                self.merge.ui_gen = self.merge.ui_gen.wrapping_add(1);
            }
        }
    }
    fn clear_mod_choices(&mut self) {
        // The merge-wide bundle default is a preference,
        // not a pick: Reset keeps it.
        let before = self.merge.mod_choices.len();
        self.merge
            .mod_choices
            .retain(|key, _| *key == mm::ConflictKey::BundleDefault);
        if self.merge.mod_choices.len() != before {
            self.merge.choices_gen = self.merge.choices_gen.wrapping_add(1);
            self.merge.choices_rev = self.merge.choices_rev.wrapping_add(1);
        }
    }

    fn merge_mods_reset_plan(&mut self) {
        self.merge.mod_plan = None;
        self.merge.mod_plan_ids.clear();
        self.merge.mod_plan_kind = MergePlanKind::Mods;
        // Mod-index picks die with the plan (reorder changes
        // what an index means); manual merged text is keyed
        // by file path and survives re-analyze/reorder.
        self.merge.mod_choices.retain(|key, choice| {
            matches!(choice, Choice::Custom(_)) || *key == mm::ConflictKey::BundleDefault
        });
        self.merge.choices_gen = self.merge.choices_gen.wrapping_add(1);
        self.merge.choices_rev = self.merge.choices_rev.wrapping_add(1);
        self.merge.validation = None;
        self.merge.adb_show_auto = false;
        self.merge.plan_cache = None;
    }

    /// Start tracking a merge worker job (progress row +
    /// Cancel): returns the sink the worker reports
    /// through. The caller clears `merge.job` when the
    /// spawn is refused, and the landing clears it via
    /// [`Self::finish_merge_job`].
    pub(crate) fn begin_labelled_job(
        &mut self,
        kind: MergeJobKind,
        total: usize,
    ) -> std::sync::Arc<dyn Fn(&'static str, usize, usize) -> bool + Send + Sync> {
        let job = MergeJobState::new(kind, total);
        let sink = job.labelled_sink();
        self.merge.job = Some(job);
        sink
    }

    fn begin_merge_job(&mut self, kind: MergeJobKind, total: usize) -> mm::MergeProgressSink {
        let job = MergeJobState::new(kind, total);
        let sink = job.sink();
        self.merge.job = Some(job);
        sink
    }

    /// The merge job landed: stop tracking it and report
    /// whether the user asked to cancel while it ran (a
    /// result that raced past the last checkpoint is
    /// discarded on landing, so Cancel always means
    /// nothing was applied).
    pub(crate) fn finish_merge_job(&mut self, kind: MergeJobKind) -> bool {
        match self.merge.job.take() {
            Some(job) if job.kind == kind => job.cancelling,
            other => {
                self.merge.job = other;
                false
            }
        }
    }

    /// Progress row for the running merge job: phase,
    /// done/total within the phase, bar, and Cancel. One
    /// row in one place (under Analyze, above the plan)
    /// so the layout below does not shift per phase.
    fn merge_job_progress_ui(&mut self, ui: &mut egui::Ui) {
        let Some(job) = &self.merge.job else {
            return;
        };
        let (label, done, total, cancellable) = match job.progress.lock() {
            Ok(cell) => (cell.label, cell.done, cell.total, cell.cancellable),
            Err(poisoned) => {
                let cell = poisoned.into_inner();
                (cell.label, cell.done, cell.total, cell.cancellable)
            }
        };
        let kind = job.kind;
        let cancelling = job.cancelling;
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                egui::RichText::new(format!("{} — {label}", kind.label()))
                    .strong()
                    .color(ACCENT),
            );
            if total > 0 {
                ui.label(format!("{done}/{total}"));
                let fraction = done as f32 / total.max(1) as f32;
                ui.add(
                    egui::ProgressBar::new(fraction.clamp(0.0, 1.0))
                        .desired_width(180.0),
                );
            }
            let can_cancel = cancellable && !cancelling;
            let cancel_hover = if kind == MergeJobKind::Export {
                self.t("ui_cancel_export_hover")
            } else {
                "Stops at the next checkpoint. Nothing is written and your selection and picks stay as they are."
                    .to_owned()
            };
            if ui
                .add_enabled(can_cancel, egui::Button::new("Cancel"))
                .on_hover_text(cancel_hover)
                .clicked()
                && let Some(job) = &mut self.merge.job
            {
                job.cancel
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                job.cancelling = true;
            }
            if cancelling {
                muted_small(ui, "cancelling…");
            } else if !cancellable {
                muted_small(ui, "finishing this step…");
            }
        });
    }

    /// Whether the manifest form still says what a build
    /// ran from (the created date is excluded: midnight
    /// rolling over mid-build is not a user edit).
    fn merge_meta_matches_form(&self, meta: &MergeMeta) -> bool {
        let current = self.merge_meta();
        current.id == meta.id
            && current.name == meta.name
            && current.description == meta.description
            && current.author == meta.author
            && current.version == meta.version
    }

    /// Start the export a finished build was waiting on,
    /// once the build job's JobDone freed the busy slot.
    /// Called from the JobDone/failure handlers in the
    /// same poll drain as the landing, so nothing the
    /// user does can interleave between build and export.
    pub(crate) fn start_pending_merge_export(&mut self) {
        if self.busy.is_some() {
            return;
        }
        let Some(pending) = self.merge.pending_export.take() else {
            return;
        };
        match pending {
            PendingMergeExport::Install { id } => {
                let index = self.forge().mods.iter().position(|m| m.id == id);
                match index {
                    Some(index) => self.start_export(
                        index,
                        GameRunningGate::Ask,
                        super::IncompleteLoadGate::Refuse,
                    ),
                    None => self.warn(format!(
                        "Merged mod {id} is no longer loaded; export it from the Mods page."
                    )),
                }
            }
            PendingMergeExport::Folder {
                folder_mode,
                id,
                dest,
                root,
                ids,
                choices_rev,
                kind,
                game_dir,
                config_dir,
                out,
            } => {
                let single_data_pak = kind == MergePlanKind::Pak;
                let sink = self.begin_labelled_job(MergeJobKind::Export, 9);
                let spawned = self.spawn_job("ui_loading", move |tx| {
                    let result = modforge_core::services::export_merged_to_folder_progress(
                        &out.data,
                        &game_dir,
                        &config_dir,
                        &root,
                        modforge_core::services::MergePrefiles {
                            copies: &out.copies,
                            provenance: &out.provenance,
                        },
                        modforge_core::services::ExportOptions {
                            allow_incomplete_load: false,
                            single_data_pak,
                            pak_split_limit: None,
                            loose_overrides_last: out.loose_overrides_last,
                        },
                        Some(&sink),
                    )
                    .map(|exported| exported.outcome);
                    let _ = tx.send(JobMsg::MergeFolderExported {
                        folder_mode,
                        id,
                        dest,
                        ids,
                        choices_rev,
                        result,
                    });
                });
                if !spawned {
                    self.merge.job = None;
                    self.warn(
                        "Merged mod built but its export could not start (another job is running); merge again to export it."
                            .to_owned(),
                    );
                }
            }
        }
    }

    /// Analyze on a worker: selected metadata-only mods
    /// full-load there (clones carry in-memory edits,
    /// preserved over disk), the plan computes there, and
    /// the loaded mods swap back in so badges/plan/run
    /// all see the same pools. The UI stays usable;
    /// progress + Cancel render from `merge.job`, and a
    /// landing the selection/picks/strategy moved past is
    /// discarded with the picks preserved.
    pub(crate) fn merge_mods_analyze(&mut self) {
        if self.busy.is_some() {
            self.warn_key("ui_busy", &[]);
            return;
        }
        let Some(game_dir) = self.game_dir_or_warn() else {
            return;
        };
        let ids = self.selected_mod_ids();
        // One popup listing every over-limit selected mod.
        if !self.gate_large_load(&ids, crate::app::LargeLoadAction::MergeAnalyze) {
            return;
        }
        let folder_mode = self.merge.folder_mode;
        let Some(mut sel) = self.merge_pool_clones(&ids) else {
            self.warn("A selected mod is no longer loaded. Pick mods again.".to_owned());
            return;
        };
        for m in &mut sel {
            if self.large_load_confirmed.get(&m.id) == Some(&m.load_bytes()) {
                m.allow_large_load = true;
            }
        }
        if self.loose_overrides_refused(ids.len() == 1) {
            return;
        }
        let Some(options) = self.merge_options() else {
            return;
        };
        let choices_rev = self.merge.choices_rev;
        // Merge always loads every icon raw, whatever the
        // preview setting says: fallback-only left the icon
        // pool empty, so icons merged as loose files and
        // counts said "0 icons loaded". The large-mod gate
        // above already covers the memory cost.
        let icon_loading = modforge_core::services::IconLoading::All;
        // Exactly one mod selected: pak merge — its paks
        // are the sources, same plan/conflict UI.
        let kind = if ids.len() == 1 {
            MergePlanKind::Pak
        } else {
            MergePlanKind::Mods
        };
        for m in &sel {
            if m.is_metadata() {
                self.mod_content_loading.insert(m.id.clone());
            }
        }
        let loading_ids: Vec<String> = sel
            .iter()
            .filter(|m| m.is_metadata())
            .map(|m| m.id.clone())
            .collect();
        let sink = self.begin_merge_job(MergeJobKind::Analyze, sel.len());
        let spawned = self.spawn_job("ui_loading", move |tx| {
            // Full-load per mod with a checkpoint between
            // mods: cancel keeps the mods loaded so far
            // (they swap back in) and produces no plan.
            let total = sel.len();
            let mut loaded_count = 0;
            let mut cancelled = false;
            for (index, m) in sel.iter_mut().enumerate() {
                if !sink(mm::MergeProgress {
                    phase: mm::MergePhase::LoadingSources,
                    done: index,
                    total,
                }) {
                    cancelled = true;
                    break;
                }
                m.ensure_content_loaded(icon_loading);
                loaded_count = index + 1;
            }
            let (loaded, plan) = if cancelled {
                (sel.into_iter().take(loaded_count).collect(), None)
            } else {
                let refs: Vec<&ModData> = sel.iter().collect();
                let plan = match kind {
                    MergePlanKind::Pak => mm::plan_pak_merge_with_options_progress(
                        &sel[0],
                        &game_dir,
                        &options,
                        Some(&sink),
                    ),
                    MergePlanKind::Mods if folder_mode => {
                        mm::plan_folder_mods_with_options_progress(
                            &refs,
                            &game_dir,
                            &options,
                            Some(&sink),
                        )
                    }
                    MergePlanKind::Mods => {
                        mm::plan_with_options_progress(&refs, &game_dir, &options, Some(&sink))
                    }
                };
                (sel, plan.ok().map(Box::new))
            };
            let _ = tx.send(JobMsg::ModMergePlan {
                folder_mode,
                loaded,
                ids,
                kind,
                choices_rev,
                options,
                plan,
            });
        });
        if !spawned {
            self.merge.job = None;
            for id in loading_ids {
                self.mod_content_loading.remove(&id);
            }
        }
    }

    #[allow(
        clippy::too_many_arguments,
        clippy::needless_pass_by_value,
        reason = "one landing message, fields named at the send site"
    )]
    pub(crate) fn on_mod_merge_plan(
        &mut self,
        folder_mode: bool,
        loaded: Vec<ModData>,
        ids: Vec<String>,
        kind: MergePlanKind,
        choices_rev: u64,
        options: mm::MergeOptions,
        plan: Option<mm::ModMergePlan>,
    ) {
        let cancelling = self.finish_merge_job(MergeJobKind::Analyze);
        // The job is over either way: a cancel during the
        // full-load returns only the loaded prefix, so the
        // rest of the selection must not stay "loading".
        for id in &ids {
            self.mod_content_loading.remove(id);
        }
        // Mode switched while analyzing: this plan is for
        // the other pool (ids may collide across pools).
        if folder_mode != self.merge.folder_mode {
            for m in &loaded {
                self.mod_content_loading.remove(&m.id);
            }
            return;
        }
        if folder_mode {
            // Swap full-loaded candidates back into the
            // scan, same metadata-only guard as installed.
            let mut warnings = Vec::new();
            if let Some(scan) = &mut self.merge.folder_scan {
                for m in loaded {
                    self.mod_content_loading.remove(&m.id);
                    if let Some(slot) = scan.mods.iter_mut().find(|x| x.id == m.id)
                        && slot.is_metadata()
                    {
                        warnings.extend(
                            m.load_warnings
                                .iter()
                                .filter(|w| !slot.load_warnings.contains(w))
                                .cloned(),
                        );
                        *slot = m;
                    }
                }
            }
            for warning in warnings {
                self.warn(warning);
            }
        } else {
            self.apply_mod_content_loaded(loaded);
        }
        // Cancelled (or raced past the last checkpoint
        // after Cancel): no plan lands, the previous
        // plan/picks/selection are exactly as they were.
        let Some(plan) = plan.filter(|_| !cancelling) else {
            self.success("Merge analyze cancelled — selection and picks unchanged.".to_owned());
            return;
        };
        // Selection, picks or strategy moved on while
        // analyzing: the plan is for a state that no
        // longer exists. Discard it; the picks the user
        // just made are newer work, never overwritten.
        if self.selected_mod_ids() != ids
            || self.merge.choices_rev != choices_rev
            || self.merge_options_quiet().as_ref() != Some(&options)
        {
            self.warn(
                "Merge analyze discarded: the selection, picks or merge options changed while it ran. Find conflicts again."
                    .to_owned(),
            );
            return;
        }
        self.apply_merge_plan(ids, kind, plan);
    }

    fn apply_merge_plan(&mut self, ids: Vec<String>, kind: MergePlanKind, plan: mm::ModMergePlan) {
        // Labels/counts/columns once here, not per frame.
        // Pak merge labels are the pak filenames (plus the
        // loose-files source), in source order.
        let labels: std::sync::Arc<[String]> = match kind {
            MergePlanKind::Mods => ids
                .iter()
                .map(|id| {
                    self.merge_pool()
                        .iter()
                        .find(|m| &m.id == id)
                        .map_or_else(|| id.clone(), mod_title)
                })
                .collect(),
            MergePlanKind::Pak => {
                let game_dir = self.forge().user_config.game_dir.clone();
                let summary = self
                    .merge_pool()
                    .iter()
                    .find(|m| Some(&m.id) == ids.first())
                    .map(|m| mm::pak_merge_summary(m, &game_dir))
                    .unwrap_or_default();
                self.merge.pak_summary = ids.first().map(|id| (id.clone(), summary.clone()));
                summary.into_iter().map(|s| s.label).collect()
            }
        };
        if kind == MergePlanKind::Pak
            && let Some(id) = ids.first().cloned()
            && let Some(title) = self
                .merge_pool()
                .iter()
                .find(|m| m.id == id)
                .map(|m| m.title().to_owned())
        {
            // Defaults only: never clobber what the user typed.
            if self.merge.mod_name.trim().is_empty() || self.merge.mod_name == "Merged Mod" {
                self.merge.mod_name = format!("{title} (single pak)");
            }
            if self.merge.mod_id.trim().is_empty() || self.merge.mod_id.starts_with("merged_mod") {
                let mut candidate = format!("{id}_pak");
                let mut n = 2;
                while self.forge().mods.iter().any(|m| m.id == candidate)
                    || self.merge_pool().iter().any(|m| m.id == candidate)
                {
                    candidate = format!("{id}_pak{n}");
                    n += 1;
                }
                self.merge.mod_id = candidate;
            }
            if self.merge.mod_description.trim().is_empty() {
                self.merge.mod_description = format!("Single-pak consolidation of {title}");
            }
        }
        let cache = MergePlanCache {
            adb_auto: plan.adb_diffs.iter().map(mm::AdbFileDiff::auto_count).sum(),
            has_duplicate_id: plan
                .conflicts
                .iter()
                .any(|c| c.kind() == ConflictKind::DuplicateId),
            other: plan
                .conflicts
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    !matches!(
                        c.kind(),
                        ConflictKind::Adb | ConflictKind::Xml | ConflictKind::Lua
                    )
                })
                .map(|(i, _)| i)
                .collect(),
            diffs: plan
                .adb_diffs
                .iter()
                .chain(plan.xml_diffs.iter())
                .chain(plan.lua_diffs.iter())
                .map(|diff| MergeDiffCache {
                    auto: diff.auto_count(),
                    conflicts: diff.conflict_count(),
                    columns: adb_columns(diff, labels.len())
                        .into_iter()
                        .map(|c| (c.mod_index, c.width))
                        .collect(),
                    shown: None,
                    heights: vec![None; diff.entries.len()],
                })
                .collect(),
            labels,
            unresolved: None,
            hunk_offsets: None,
        };
        self.merge_mods_reset_plan();
        self.merge.mod_plan = Some(plan);
        self.merge.mod_plan_ids = ids;
        self.merge.mod_plan_kind = kind;
        self.merge.plan_cache = Some(cache);
    }

    /// Manifest fields for the merged mod from the merge
    /// form; empty author/version keep their defaults.
    fn merge_meta(&self) -> MergeMeta {
        let author = self.merge.mod_author.trim();
        let version = self.merge.mod_version.trim();
        MergeMeta {
            id: self.merge.mod_id.trim().to_owned(),
            name: self.merge.mod_name.trim().to_owned(),
            description: self.merge.mod_description.trim().to_owned(),
            author: if author.is_empty() {
                self.forge().user_config.user_name.clone()
            } else {
                author.to_owned()
            },
            version: if version.is_empty() {
                "1.0".into()
            } else {
                version.to_owned()
            },
            created: modforge_core::util::today(),
        }
    }

    /// Fresh state after a finished merge: no
    /// plan/conflicts/picks/selection or name/id may
    /// linger. The output root stays, like the pak-merge
    /// output path, for the next bundle.
    fn clear_finished_merge(&mut self, folder_mode: bool) {
        self.merge_mods_reset_plan();
        // Only the pool the merge ran from loses its
        // selection; the other pool's picks are not
        // leftovers of this merge.
        if folder_mode {
            self.merge.folder_sel.clear();
        } else {
            self.merge.mod_sel.clear();
        }
        self.merge.mod_id.clear();
        self.merge.mod_name.clear();
        self.merge.mod_author.clear();
        self.merge.mod_version.clear();
        self.merge.mod_description.clear();
    }

    /// Build the merged mod on a worker. Nothing is
    /// written by the build itself: the landing either
    /// installs the output and starts its export, or
    /// queues the folder export — so cancelling, or a
    /// landing the selection/picks/form moved past,
    /// leaves no partial output and keeps the plan and
    /// picks for a retry. Returns whether the job spawned.
    fn merge_mods_run(&mut self) -> bool {
        if self.busy.is_some() {
            self.warn_key("ui_busy", &[]);
            return false;
        }
        let Some(game_dir) = self.game_dir_or_warn() else {
            return false;
        };
        let ids = self.merge.mod_plan_ids.clone();
        let meta = self.merge_meta();
        let kind = self.merge.mod_plan_kind;
        let folder_mode = self.merge.folder_mode;
        let choices_rev = self.merge.choices_rev;
        if self.loose_overrides_refused(kind == MergePlanKind::Pak) {
            return false;
        }
        let Some(options) = self.merge_options() else {
            return false;
        };
        let output_root = self.merge.mod_output_root.trim().to_owned();
        let choices = self.merge.mod_choices.clone();
        let Some(sel) = self.merge_pool_clones(&ids) else {
            self.modal = Some(Modal::Message {
                title: "Merge failed".into(),
                body: "A selected mod is no longer loaded. Analyze again.".into(),
            });
            self.merge_mods_reset_plan();
            return false;
        };
        let sink = self.begin_merge_job(MergeJobKind::Build, sel.len());
        let spawned = self.spawn_job("ui_loading", move |tx| {
            let refs: Vec<&ModData> = sel.iter().collect();
            let result = match kind {
                MergePlanKind::Pak => mm::build_pak_merge_with_options_progress(
                    &sel[0],
                    &game_dir,
                    &choices,
                    &options,
                    &meta,
                    Some(&sink),
                ),
                MergePlanKind::Mods if folder_mode => mm::build_folder_mods_with_options_progress(
                    &refs,
                    &game_dir,
                    &choices,
                    &options,
                    &meta,
                    Some(&sink),
                ),
                MergePlanKind::Mods => mm::build_with_options_progress(
                    &refs,
                    &game_dir,
                    &choices,
                    &options,
                    &meta,
                    Some(&sink),
                ),
            }
            .map(Box::new);
            let _ = tx.send(JobMsg::MergeBuilt {
                folder_mode,
                ids,
                kind,
                choices_rev,
                options,
                meta,
                output_root,
                game_dir,
                result,
            });
        });
        if !spawned {
            self.merge.job = None;
        }
        spawned
    }

    /// Build landed. Cancel/stale/failure keep the plan,
    /// picks and form exactly as they are and write
    /// nothing; success installs (or queues the folder
    /// export) and clears the finished merge, with the
    /// export itself starting at JobDone (see
    /// [`PendingMergeExport`]).
    #[allow(
        clippy::too_many_arguments,
        clippy::needless_pass_by_value,
        reason = "one landing message, fields named at the send site"
    )]
    pub(crate) fn on_merge_built(
        &mut self,
        folder_mode: bool,
        ids: Vec<String>,
        kind: MergePlanKind,
        choices_rev: u64,
        options: mm::MergeOptions,
        meta: MergeMeta,
        output_root: String,
        game_dir: String,
        result: Result<Box<mm::MergeOutput>, mm::MergeBuildError>,
    ) {
        let cancelling = self.finish_merge_job(MergeJobKind::Build);
        if cancelling || matches!(result, Err(mm::MergeBuildError::Cancelled)) {
            self.success(
                "Merge cancelled — nothing was written, plan and picks unchanged.".to_owned(),
            );
            return;
        }
        // Anything the build read moved while it ran: the
        // output is for a merge the page no longer shows.
        // Discard it whole; exporting it would ship picks
        // or a form the user already changed.
        let stale = folder_mode != self.merge.folder_mode
            || self.merge.mod_plan_ids != ids
            || self.selected_mod_ids() != ids
            || self.merge.choices_rev != choices_rev
            || self.merge_options_quiet().as_ref() != Some(&options)
            || self.merge.mod_output_root.trim() != output_root
            || !self.merge_meta_matches_form(&meta);
        if stale {
            self.warn(
                "Merge build discarded: the selection, picks or form changed while it built. Nothing was written; merge again."
                    .to_owned(),
            );
            return;
        }
        let out = match result {
            Ok(out) => *out,
            Err(mm::MergeBuildError::Failed(body)) => {
                // Stale plan (a mod changed since Analyze)
                // → refresh it.
                if body.contains("no longer loaded") {
                    self.merge_mods_reset_plan();
                }
                self.modal = Some(Modal::Message {
                    title: "Merge failed".into(),
                    body,
                });
                return;
            }
            Err(mm::MergeBuildError::Cancelled) => return,
        };
        let id = meta.id;
        if !output_root.is_empty() {
            // Chosen output folder: export the bundle
            // there, install nothing, add nothing to the
            // loaded mods. Plan/picks/form stay until the
            // export lands Ok (see on_merge_folder_exported),
            // so a failure retries from the same state.
            let root = PathBuf::from(output_root);
            self.merge.pending_export = Some(PendingMergeExport::Folder {
                folder_mode,
                dest: root.join(&id),
                root,
                id,
                ids,
                choices_rev,
                kind,
                game_dir,
                config_dir: self.forge().config_dir.clone(),
                out: Box::new(out),
            });
            return;
        }
        // A mod with this id appeared while building
        // (import/rescan): never push a duplicate or
        // export over it.
        if self.forge().mods.iter().any(|m| m.id == id) {
            self.modal = Some(Modal::Message {
                title: "Merge failed".into(),
                body: format!(
                    "A loaded mod already uses id {id}. Nothing was written; pick another id and merge again."
                ),
            });
            return;
        }
        let forge = self.forge_mut();
        forge.mods.push(out.data);
        let idx = forge.mods.len() - 1;
        self.mark_unexported(idx);
        self.merge.pending_copies = Some(super::PendingMergeCopies {
            mod_id: id.clone(),
            copies: out.copies,
            provenance: out.provenance,
            single_data_pak: kind == MergePlanKind::Pak,
            loose_overrides_last: out.loose_overrides_last,
        });
        // pending_copies stays: the export needs it.
        self.clear_finished_merge(folder_mode);
        self.success(if kind == MergePlanKind::Pak {
            format!(
                "Consolidated into {id} — exporting as a single Data pak now. The original mod is untouched."
            )
        } else {
            format!("Merged into {id} — exporting it now. Pick mods to merge again.")
        });
        self.merge.pending_export = Some(PendingMergeExport::Install { id });
    }

    /// Merge to a chosen folder landed: success clears
    /// the finished merge like the install flow; failure
    /// leaves plan/picks/form untouched for a retry.
    pub(crate) fn on_merge_folder_exported(
        &mut self,
        folder_mode: bool,
        id: &str,
        dest: &std::path::Path,
        ids: &[String],
        choices_rev: u64,
        result: Result<modforge_core::services::FullExportOutcome, modforge_core::error::Error>,
    ) {
        self.finish_merge_job(MergeJobKind::Export);
        match result {
            Ok(full) => {
                // Only clear the form the merge ran from:
                // a selection/pick/id change while the
                // export ran is newer work, not leftovers.
                if folder_mode == self.merge.folder_mode
                    && self.merge.mod_plan_ids == ids
                    && self.merge.choices_rev == choices_rev
                    && self.merge.mod_id.trim() == id
                {
                    self.clear_finished_merge(folder_mode);
                }
                self.success(format!(
                    "Merged into {id} at {} — not installed into the game. Import or open that folder to use it.",
                    dest.display()
                ));
                let done = full.outcome;
                if let Some(warning) = done.backup_warning {
                    self.warn(warning);
                }
                for warning in done
                    .warnings
                    .iter()
                    .chain(done.lossy_warnings.iter())
                    .take(10)
                {
                    self.warn(warning.clone());
                }
                let total = done.warnings.len() + done.lossy_warnings.len();
                if total > 10 {
                    self.warn(format!("…and {} more merge warnings", total - 10));
                }
            }
            // A user-cancelled export is not a failure:
            // same text, warning toast instead of error.
            Err(error) if error.is_cancelled() => self.warn(error.to_string()),
            Err(error) => self.error(error.to_string()),
        }
    }

    /// Pre-export check: build the merged mod on a worker
    /// (clones of the selected mods, current picks) and
    /// validate what export would produce, via a scratch
    /// export that is deleted afterwards. Nothing is
    /// installed and no output folder is touched; the
    /// findings render in the merge page, keyed to the
    /// state checked. Progress + Cancel cover the build;
    /// the scratch export/check step itself is not
    /// cancellable (the button disables there).
    fn merge_validate_run(&mut self) {
        if self.busy.is_some() {
            self.warn_key("ui_busy", &[]);
            return;
        }
        let Some(game_dir) = self.game_dir_or_warn() else {
            return;
        };
        let ids = self.merge.mod_plan_ids.clone();
        let meta = self.merge_meta();
        let kind = self.merge.mod_plan_kind;
        let choices_rev = self.merge.choices_rev;
        let choices = self.merge.mod_choices.clone();
        if self.loose_overrides_refused(kind == MergePlanKind::Pak) {
            return;
        }
        let Some(options) = self.merge_options() else {
            return;
        };
        let config_dir = self.forge().config_dir.clone();
        let folder_mode = self.merge.folder_mode;
        let Some(sel) = self.merge_pool_clones(&ids) else {
            self.warn("A selected mod is no longer loaded. Analyze again.".to_owned());
            return;
        };
        let mod_id = meta.id.clone();
        let sink = self.begin_merge_job(MergeJobKind::Check, sel.len());
        let progress = self
            .merge
            .job
            .as_ref()
            .map(|job| std::sync::Arc::clone(&job.progress));
        let spawned = self.spawn_job("ui_loading", move |tx| {
            let refs: Vec<&ModData> = sel.iter().collect();
            let built = match kind {
                MergePlanKind::Pak => mm::build_pak_merge_with_options_progress(
                    &sel[0],
                    &game_dir,
                    &choices,
                    &options,
                    &meta,
                    Some(&sink),
                ),
                MergePlanKind::Mods if folder_mode => mm::build_folder_mods_with_options_progress(
                    &refs,
                    &game_dir,
                    &choices,
                    &options,
                    &meta,
                    Some(&sink),
                ),
                MergePlanKind::Mods => mm::build_with_options_progress(
                    &refs,
                    &game_dir,
                    &choices,
                    &options,
                    &meta,
                    Some(&sink),
                ),
            };
            let (cancelled, result) = match built {
                Err(mm::MergeBuildError::Cancelled) => (
                    true,
                    Err(modforge_core::error::Error::msg("merge cancelled")),
                ),
                Err(mm::MergeBuildError::Failed(message)) => {
                    (false, Err(modforge_core::error::Error::msg(message)))
                }
                Ok(out) => {
                    // Past the cancellable build: say so in
                    // the progress row instead of letting
                    // Cancel promise a stop it cannot do.
                    if let Some(progress) = &progress
                        && let Ok(mut cell) = progress.lock()
                    {
                        cell.label = "Exporting scratch + checking";
                        cell.done = 0;
                        cell.total = 0;
                        cell.cancellable = false;
                    }
                    let result = modforge_core::services::validate_merged_output(
                        &out.data,
                        &game_dir,
                        &config_dir,
                        modforge_core::services::MergePrefiles {
                            copies: &out.copies,
                            provenance: &out.provenance,
                        },
                        modforge_core::services::ExportOptions {
                            allow_incomplete_load: false,
                            single_data_pak: kind == MergePlanKind::Pak,
                            pak_split_limit: None,
                            loose_overrides_last: options.loose_overrides_last,
                        },
                    )
                    .map(Box::new);
                    (false, result)
                }
            };
            let _ = tx.send(JobMsg::MergeValidated {
                folder_mode,
                ids,
                choices_rev,
                mod_id,
                kind,
                cancelled,
                result,
            });
        });
        if !spawned {
            self.merge.job = None;
        }
    }

    #[allow(
        clippy::too_many_arguments,
        clippy::needless_pass_by_value,
        reason = "one landing message, fields named at the send site"
    )]
    pub(crate) fn on_merge_validated(
        &mut self,
        folder_mode: bool,
        ids: Vec<String>,
        choices_rev: u64,
        mod_id: String,
        kind: MergePlanKind,
        cancelled: bool,
        result: Result<Box<modforge_core::validate::ValidationReport>, modforge_core::error::Error>,
    ) {
        let cancelling = self.finish_merge_job(MergeJobKind::Check);
        // Mode switched while checking: findings for the
        // other pool must not land as this merge's.
        if folder_mode != self.merge.folder_mode {
            return;
        }
        if cancelled || cancelling {
            self.success("Merged-result check cancelled — plan and picks unchanged.".to_owned());
            return;
        }
        match result {
            Ok(report) => {
                let (errors, warnings, infos) = report.counts();
                self.merge.validation = Some(super::MergeValidation {
                    ids,
                    choices_rev,
                    mod_id,
                    kind,
                    report: *report,
                });
                self.success(format!(
                    "Merged-result check: {errors} error(s), {warnings} warning(s), {infos} info — findings in the merge page"
                ));
            }
            Err(error) => self.error(error.to_string()),
        }
    }

    /// Source pool toggle plus, in folder mode, the
    /// source-folder/mask/Scan controls and the skipped
    /// list. Picking or typing never scans — Scan is the
    /// explicit trigger (no autoload), and a scan whose
    /// fields have since changed says so instead of
    /// presenting itself as current.
    fn merge_source_mode_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Sources:");
            for (folder, label, hint) in [
                (
                    false,
                    "Installed mods",
                    "Merge mods loaded from the game's Mods folder",
                ),
                (
                    true,
                    "Folder of unzipped mods",
                    "Merge Source/<mod>/Data|Localization folders without installing them into the game first; originals stay untouched",
                ),
            ] {
                if ui
                    .radio(
                        self.merge.folder_mode == folder,
                        egui::RichText::new(label).color(TEXT),
                    )
                    .on_hover_text(hint)
                    .clicked()
                    && self.merge.folder_mode != folder
                {
                    self.merge.folder_mode = folder;
                    // Same modid can exist in both pools:
                    // plan/picks from the other pool must
                    // not carry over. Selections stay apart.
                    self.merge_mods_reset_plan();
                    self.clear_mod_choices();
                    self.merge.mod_custom.clear();
                    self.merge.pak_summary = None;
                    self.merge.overlap_cache = None;
                }
            }
        });
        if !self.merge.folder_mode {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Source folder:");
            ui.add(
                egui::TextEdit::singleline(&mut self.merge.folder_root)
                    .desired_width(320.0)
                    .hint_text("folder containing unzipped mod folders"),
            );
            if ui.button("Pick…").clicked()
                && let Some(dir) = pick_folder()
            {
                self.merge.folder_root = dir.display().to_string();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Exclude masks:");
            ui.add(
                egui::TextEdit::singleline(&mut self.merge.folder_masks)
                    .desired_width(200.0)
                    .hint_text("_*, .*"),
            );
            let can = !self.merge.folder_root.trim().is_empty() && self.busy.is_none();
            if ui
                .add_enabled(can, egui::Button::new("Scan folder"))
                .on_hover_text(
                    "List the mod folders inside the source folder (read-only; nothing is installed or written). Masks are wildcards on folder names: * = any run, ? = one character, comma separated.",
                )
                .clicked()
            {
                self.merge_folder_scan_run();
            }
            muted_small(
                ui,
                "Wildcards on folder names, comma separated; applied on Scan. Every candidate starts ticked — untick the exceptions.",
            );
        });
        let Some(scan) = &self.merge.folder_scan else {
            return;
        };
        let stale = std::path::Path::new(self.merge.folder_root.trim()) != scan.root
            || !mm::masks_match_text(&scan.masks, &self.merge.folder_masks);
        ui.horizontal_wrapped(|ui| {
            cfg_badge(
                ui,
                &format!("{} mod folder(s)", scan.mods.len()),
                if scan.mods.is_empty() { WARNING } else { SUCCESS },
            );
            if !scan.skipped.is_empty() {
                cfg_badge(
                    ui,
                    &format!("{} skipped", scan.skipped.len()),
                    WARNING,
                );
            }
            if stale {
                muted_small(
                    ui,
                    "Source folder or masks changed since this scan — Scan again to apply; the list below is from the last scan.",
                );
            }
        });
        if !scan.skipped.is_empty() {
            // Skipped folders with reasons, never silent.
            // Capped rendering like validation findings;
            // the count above stays exact.
            // Borrowed rows: cloning up to 200 name/reason
            // pairs per frame (even collapsed) bought
            // nothing — the closure only reads them.
            let total = scan.skipped.len();
            let shown = total.min(200);
            egui::CollapsingHeader::new(
                egui::RichText::new(format!(
                    "Skipped ({total}) — why each folder is not merging"
                ))
                .color(WARNING),
            )
            .id_salt("merge_folder_skipped")
            .show(ui, |ui| {
                for entry in scan.skipped.iter().take(shown) {
                    muted_small(ui, format!("• {} — {}", entry.name, entry.reason));
                }
                if total > shown {
                    muted_small(ui, format!("…and {} more skipped", total - shown));
                }
            });
        }
        ui.add_space(4.0);
    }

    fn merge_mods_body(&mut self, ui: &mut egui::Ui) {
        if !self.merge_mods_intro(ui) {
            return;
        }
        self.merge_source_mode_row(ui);
        let folder_mode = self.merge.folder_mode;
        // Rows borrow the active pool's mods; the selection
        // is taken out so the row closures can mutate it
        // without cloning every id/title per frame.
        let mut mod_sel = if folder_mode {
            std::mem::take(&mut self.merge.folder_sel)
        } else {
            std::mem::take(&mut self.merge.mod_sel)
        };
        let rows = merge_mod_rows(self.merge_pool());
        if rows.is_empty() {
            if folder_mode {
                muted_label(
                    ui,
                    if self.merge.folder_scan.is_some() {
                        "No mod folders in the last scan — check the skipped list and masks above, then Scan again."
                    } else {
                        "Pick a folder of unzipped mods and Scan it — nothing is installed."
                    },
                );
            } else {
                muted_label(ui, "You need at least one loaded mod to merge.");
            }
            if folder_mode {
                self.merge.folder_sel = mod_sel;
            } else {
                self.merge.mod_sel = mod_sel;
            }
            return;
        }
        prune_merge_selection(&mut mod_sel, &rows);
        // ── 1. pick mods ────────────────────────────────────────────
        let mod_order_label = (!folder_mode).then(|| {
            (
                self.t("ui_merge_mod_order"),
                self.t("ui_merge_mod_order_hover"),
            )
        });
        let preset_clicked = merge_pick_mods_header(
            ui,
            &rows,
            &mut mod_sel,
            mod_order_label
                .as_ref()
                .map(|(label, hover)| (label.as_str(), hover.as_str())),
        );
        // Preset messages toast after the pool borrow ends
        // (rows borrow the mods; toasts mutate self).
        let preset_messages: Vec<(bool, String)> = if preset_clicked {
            let pairs: Vec<(String, String)> = rows
                .iter()
                .map(|r| (r.id.to_owned(), r.folder.to_owned()))
                .collect();
            let game_dir = self
                .forge
                .as_ref()
                .map(|f| f.user_config.game_dir.clone())
                .unwrap_or_default();
            apply_mod_order_preset(&game_dir, &pairs, &mut mod_sel)
        } else {
            Vec::new()
        };
        let sel_pos = merge_selection_positions(&rows, &mod_sel);
        let (open_mod, reorder) =
            merge_mod_row_list(ui, &rows, &sel_pos, &mut mod_sel, !folder_mode);
        if let Some((id, delta)) = reorder {
            // A real move changes selected_mod_ids, so the
            // stale-plan check below resets the analysis.
            move_merge_selection(&mut mod_sel, &id, delta);
        }
        // Conflict Checker scans installed mods only; its
        // overlap counts would mislabel folder sources.
        let overlap_inputs = merge_overlap_inputs(
            !folder_mode && self.conflict_report.is_some(),
            self.conflict_report_gen,
            self.merge.overlap_cache.as_ref(),
            &rows,
            &sel_pos,
            &mod_sel,
        );
        drop(rows);
        for (is_warning, message) in preset_messages {
            if is_warning {
                self.warn(message);
            } else {
                self.info(message);
            }
        }
        if folder_mode {
            self.merge.folder_sel = mod_sel;
        } else {
            self.merge.mod_sel = mod_sel;
        }
        if let Some(i) = open_mod {
            self.open_mod_edit(i);
            return;
        }
        let ids = self.selected_mod_ids();
        if self.merge.mod_plan.is_some() && ids != self.merge.mod_plan_ids {
            self.merge_mods_reset_plan(); // selection changed: plan is stale
        }

        // ── 2. analyze ──────────────────────────────────────────────
        ui.add_space(8.0);
        self.seed_merge_options();
        self.merge_loose_strategy_row(ui);
        self.merge_loc_fallback_row(ui);
        self.merge_loose_overrides_row(ui);
        self.merge_bundle_default_row(ui);
        if ids.len() == 1 {
            self.merge_pak_panel(ui, &ids[0]);
        } else {
            self.merge_analyze_row(ui, &ids);
            if !folder_mode {
                self.merge_overlap_note(ui, &overlap_inputs);
            }
        }
        if !matches!(
            self.merge.job.as_ref().map(|job| job.kind),
            Some(MergeJobKind::PakAnalyze | MergeJobKind::PakMerge)
        ) {
            self.merge_job_progress_ui(ui);
        }
        self.merge_mods_plan_section(ui);
    }

    /// Intro text plus the not-loaded gate; false means
    /// nothing more to render this frame.
    fn merge_mods_intro(&mut self, ui: &mut egui::Ui) -> bool {
        muted_small(
            ui,
            "Combine loaded mods into one new mod — or select exactly one mod to pak-merge \
             its Data paks into a single Data/<modid>.pak (the Steam Workshop form). Folder \
             source merges a folder of unzipped mods without installing them first. Whatever \
             only one source touches, or where sources agree, merges on its own. Where they \
             disagree you pick the winner per key / attribute, like a git merge. Your \
             original mods stay untouched.",
        );
        ui.add_space(6.0);
        if !self.merge.folder_mode && !self.forge.as_ref().is_some_and(|f| f.mods_loaded) {
            muted_label(ui, "Mods aren't loaded yet.");
            let label = self.queued_load_label(&crate::app::QueuedLoad::Mods, "Load mods");
            if ui.button(label.as_ref()).clicked() && self.game_dir_or_warn().is_some() {
                self.enqueue_load(crate::app::QueuedLoad::Mods);
            }
            // Folder source needs no installed mods: the
            // toggle stays reachable from here.
            self.merge_source_mode_row(ui);
            return false;
        }
        true
    }

    /// Merge options from the page state; a bad fallback
    /// chain warns by name and refuses (never a silently
    /// shortened chain).
    fn merge_options(&mut self) -> Option<mm::MergeOptions> {
        if let Some(options) = self.merge_options_quiet() {
            Some(options)
        } else {
            let chain = self.merge.loc_fallback_chain.clone();
            let error = mm::parse_fallback_chain(&chain)
                .err()
                .unwrap_or_else(|| "invalid fallback chain".into());
            self.warn(error);
            None
        }
    }

    fn merge_options_quiet(&self) -> Option<mm::MergeOptions> {
        let loc_fallback = if self.merge.loc_fallback {
            mm::parse_fallback_chain(&self.merge.loc_fallback_chain).ok()?
        } else {
            Vec::new()
        };
        Some(mm::MergeOptions {
            loose: self.merge.loose_strategy,
            loc_fallback,
            loose_overrides_last: self.merge.loose_overrides_last,
        })
    }

    /// Seed the per-merge option toggles from Settings
    /// once; afterwards the page owns them.
    fn seed_merge_options(&mut self) {
        if self.merge.merge_options_seeded {
            return;
        }
        self.merge.merge_options_seeded = true;
        if let Some(forge) = &self.forge {
            self.merge.loc_fallback = forge.user_config.merge_loc_fallback;
            self.merge.loc_fallback_chain = forge.user_config.merge_loc_fallback_chain.clone();
            self.merge.loose_overrides_last = forge.user_config.loose_overrides_last;
        }
    }

    /// Localization fallback fill toggle + chain. Off by
    /// default; wording stays honest that the game's own
    /// fallback is unproven.
    fn merge_loc_fallback_row(&mut self, ui: &mut egui::Ui) {
        let (label, note, chain_label) = (
            self.t("ui_merge_loc_fallback"),
            self.t("ui_merge_loc_fallback_note"),
            self.t("ui_merge_loc_fallback_chain"),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .checkbox(
                    &mut self.merge.loc_fallback,
                    egui::RichText::new(label).color(TEXT),
                )
                .on_hover_text(note)
                .changed()
            {
                self.merge_mods_reset_plan();
            }
            ui.add_enabled_ui(self.merge.loc_fallback, |ui| {
                ui.label(chain_label);
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.merge.loc_fallback_chain)
                            .desired_width(160.0),
                    )
                    .changed()
                {
                    self.merge_mods_reset_plan();
                }
            });
        });
    }

    /// Loose-file collision strategy radios; changing the
    /// strategy resets the analysis.
    fn merge_loose_strategy_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Loose-file collisions:");
            muted_small(ui, "(DDS textures always ask — pick the superior one)");
            for (strategy, hint) in [
                (LooseStrategy::Manual, "Pick the winner per file (default, nothing silent)"),
                (LooseStrategy::Whatever, "Last mod in merge order wins, others overwritten"),
                (LooseStrategy::KeepAll, "Keep every version renamed name__<modid>.ext (licences/docs; renamed game files won't load under the original path)"),
                (LooseStrategy::SumBy, "Combine text files into one with a section per mod (documentation; binary falls back to keep-all)"),
            ] {
                if ui
                    .radio(
                        self.merge.loose_strategy == strategy,
                        egui::RichText::new(strategy.name()).color(TEXT),
                    )
                    .on_hover_text(hint)
                    .clicked()
                    && self.merge.loose_strategy != strategy
                {
                    self.merge.loose_strategy = strategy;
                    self.merge_mods_reset_plan();
                }
            }
        });
    }

    /// Loose-overrides-last toggle: zzz pak naming,
    /// honest inference wording, refused for pak merge
    /// (single Data pak) at Analyze/Build.
    fn merge_loose_overrides_row(&mut self, ui: &mut egui::Ui) {
        let (label, note) = (
            self.t("ui_loose_overrides_last"),
            self.t("ui_loose_overrides_last_note"),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .checkbox(
                    &mut self.merge.loose_overrides_last,
                    egui::RichText::new(label).color(TEXT),
                )
                .on_hover_text(note)
                .changed()
            {
                self.merge_mods_reset_plan();
            }
        });
    }

    /// Pak merge (one mod) exports as a single Data pak,
    /// which has no load order for loose overrides to
    /// win: refuse the combination by name instead of
    /// silently dropping the toggle.
    fn loose_overrides_refused(&mut self, single: bool) -> bool {
        if single && self.merge.loose_overrides_last {
            self.warn(
                "Loose overrides load last contradicts pak merge's single Data pak (one pak has no load order to win) — turn it off or select at least two mods."
                    .to_owned(),
            );
            true
        } else {
            false
        }
    }

    /// Merge-wide bundle default: whole-row picks take
    /// their connected bundle unless the per-pick toggle
    /// says otherwise. Off unless turned on — bundle
    /// select is optional, never always. Stored in the
    /// choices map so plan/build/GUI read one state; it
    /// survives re-analyze and Reset (a preference, not a
    /// pick), and changing it re-derives defaults for
    /// picks without a per-pick toggle, never touching
    /// explicit per-conflict picks.
    fn merge_bundle_default_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Bundle picks:");
            let mut on = mm::bundle_default_on(&self.merge.mod_choices);
            if ui
                .checkbox(
                    &mut on,
                    egui::RichText::new(
                        "take the connected bundle by default (text, icon, related rows)",
                    )
                    .color(TEXT),
                )
                .on_hover_text(
                    "When you take a whole item row from one mod, its localization keys, \
                     icon set and related rows default to that mod too. Every part stays \
                     individually overridable below; a part a third mod also changes \
                     still asks separately.",
                )
                .changed()
            {
                self.set_mod_choice(mm::ConflictKey::BundleDefault, Choice::BundleToggle(on));
            }
        });
    }

    /// Pak merge panel for exactly one selected mod: its
    /// Data paks (load order) with inventory counts, the
    /// loose-files source, and the same Analyze the mod
    /// merge uses. One pak and no loose Data content is
    /// already the Workshop form — say so, disable Analyze.
    fn merge_pak_panel(&mut self, ui: &mut egui::Ui, id: &str) {
        if self
            .merge
            .pak_summary
            .as_ref()
            .is_none_or(|(cached, _)| cached != id)
        {
            let game_dir = self.forge().user_config.game_dir.clone();
            let summary = self
                .merge_pool()
                .iter()
                .find(|m| m.id == id)
                .map(|m| mm::pak_merge_summary(m, &game_dir))
                .unwrap_or_default();
            self.merge.pak_summary = Some((id.to_owned(), summary));
        }
        let summary = self
            .merge
            .pak_summary
            .as_ref()
            .map(|(_, summary)| summary.clone())
            .unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new("2 · Pak merge")
                    .strong()
                    .color(ACCENT),
            );
            muted_small(
                ui,
                "Steam Workshop allows a single Data pak per mod. This consolidates the                  selected mod's paks like merging mods, into a new single-pak mod.",
            );
        });
        for (index, source) in summary.iter().enumerate() {
            filled_frame(TITLEBAR, 6.0, (8, 4)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    cfg_badge(ui, &format!("#{}", index + 1), ACCENT);
                    ui.label(egui::RichText::new(&source.label).strong());
                    for (n, label) in source.content.nonzero() {
                        cfg_badge(ui, &format!("{n} {label}"), MUTED);
                    }
                    if source.content.is_empty() {
                        muted_small(ui, "no files");
                    }
                });
            });
            ui.add_space(2.0);
        }
        let worthwhile = mm::pak_merge_worthwhile(&summary);
        ui.horizontal(|ui| {
            let can = worthwhile && self.busy.is_none();
            if ui
                .add_enabled(can, egui::Button::new("Find conflicts"))
                .on_hover_text("Compares the mod's paks like merging mods; nothing is changed yet")
                .clicked()
            {
                self.merge_mods_analyze();
            }
            if !worthwhile {
                let pak_count = summary
                    .iter()
                    .filter(|s| s.kind == mm::PakSourceKind::Pak)
                    .count();
                muted_small(
                    ui,
                    if pak_count == 1 {
                        "Already a single Data pak — nothing to consolidate."
                    } else {
                        "No Data paks or loose Data files to consolidate."
                    },
                );
            }
        });
    }

    /// "2 · Analyze" row: Find conflicts, plus the
    /// Conflict Checker shortcut.
    fn merge_analyze_row(&mut self, ui: &mut egui::Ui, ids: &[String]) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("2 · Analyze").strong().color(ACCENT));
            let can = ids.len() >= 2 && self.busy.is_none();
            if ui
                .add_enabled(can, egui::Button::new("Find conflicts"))
                .on_hover_text("Compares the selected mods; nothing is changed yet")
                .clicked()
            {
                self.merge_mods_analyze();
            }
            if ids.len() < 2 {
                muted_small(ui, "select one mod for pak merge, or at least two to merge mods");
            }
            if ui
                .button("Open Conflict Checker")
                .on_hover_text(
                    "Scans installed paks for files several mods ship. Run it for the full picture, including mods outside your selection.",
                )
                .clicked()
            {
                self.navigate(Page::Conflicts);
            }
        });
    }

    /// Conflict Checker overlap summary (cached counts),
    /// or the tip to run it once.
    fn merge_overlap_note(&mut self, ui: &mut egui::Ui, overlap_inputs: &OverlapInputs) {
        // Overlap data from the last Conflict Checker scan, if any.
        // Cached by (report generation, selection, titles):
        // recounting scanned every report group against every
        // selected label per frame.
        if let Some((titles_hash, selected_owned)) = overlap_inputs {
            let titles_hash = *titles_hash;
            if let Some(selected_owned) = selected_owned {
                let selected: Vec<(&str, &str)> = selected_owned
                    .iter()
                    .map(|(title, folder)| (title.as_str(), folder.as_str()))
                    .collect();
                let is_sel = |l: &str| conflict_label_is_selected(l, &selected);
                let (mut inside, mut outside) = (0usize, 0usize);
                if let Some(report) = &self.conflict_report {
                    for (mods, files) in &report.groups {
                        let sel = mods.iter().filter(|l| is_sel(l)).count();
                        if sel == 0 {
                            continue;
                        }
                        if sel < mods.len() {
                            outside += files.len();
                        } else {
                            inside += files.len();
                        }
                    }
                }
                self.merge.overlap_cache = Some((
                    self.conflict_report_gen,
                    self.merge.mod_sel.clone(),
                    titles_hash,
                    inside,
                    outside,
                ));
            }
            let (inside, outside) = self
                .merge
                .overlap_cache
                .as_ref()
                .map_or((0, 0), |c| (c.3, c.4));
            muted_small(
                ui,
                format!(
                    "Last Conflict Checker scan: {inside} pak file(s) shared between your selected mods, {outside} also shipped by mods outside the selection (those stay conflicts after merging)."
                ),
            );
        } else {
            muted_small(ui, "Tip: run the Conflict Checker once to also see pak-file overlaps with other installed mods.");
        }
    }

    /// Render the current plan, restoring it afterwards
    /// unless a merge ran and consumed it.
    fn merge_mods_plan_section(&mut self, ui: &mut egui::Ui) {
        let Some(plan) = self.merge.mod_plan.take() else {
            return;
        };
        // Labels were computed at Analyze; the fallback only
        // covers a plan restored without its cache.
        let labels: std::sync::Arc<[String]> = match &self.merge.plan_cache {
            Some(cache) => std::sync::Arc::clone(&cache.labels),
            None => self.merge.mod_plan_ids.clone().into(),
        };
        let merged = self.merge_mods_plan_ui(ui, &plan, &labels);
        // A successful merge consumed the plan: restoring it
        // here resurrected the conflicts/picks/selection the
        // merge had just cleared (stale, half-visible UI).
        if !merged {
            self.merge.mod_plan = Some(plan);
        }
    }

    /// Returns true when a merge ran and consumed the plan
    /// (caller must not restore it).
    fn merge_mods_plan_ui(
        &mut self,
        ui: &mut egui::Ui,
        plan: &mm::ModMergePlan,
        labels: &[String],
    ) -> bool {
        let st = &plan.stats;
        // Bundle defaults resolve connected conflicts
        // without an explicit pick each; explicit picks
        // override them. Both maps derive from the same
        // choices the build will read.
        let bundle_defaults =
            mm::bundle_resolution(&plan.bundles, &self.merge.mod_choices).defaults;
        let bundle_resolved =
            mm::bundle_resolved_keys(&plan.bundles, &self.merge.mod_choices, &plan.conflicts);
        let unresolved = match self.merge.plan_cache.as_mut() {
            Some(cache) => match cache.unresolved {
                Some((cached_gen, count)) if cached_gen == self.merge.choices_gen => count,
                _ => {
                    let count = plan
                        .conflicts
                        .iter()
                        .filter(|c| {
                            !self.merge.mod_choices.contains_key(&c.key)
                                && !bundle_resolved.contains_key(&c.key)
                        })
                        .count();
                    cache.unresolved = Some((self.merge.choices_gen, count));
                    count
                }
            },
            None => plan
                .conflicts
                .iter()
                .filter(|c| {
                    !self.merge.mod_choices.contains_key(&c.key)
                        && !bundle_resolved.contains_key(&c.key)
                })
                .count(),
        };
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            cfg_badge(ui, &format!("{} items", st.items), MUTED);
            cfg_badge(ui, &format!("{} config", st.config), MUTED);
            cfg_badge(ui, &format!("{} text", st.localization), MUTED);
            if st.loc_filled > 0 {
                cfg_badge(ui, &format!("{} fallback-filled", st.loc_filled), WARNING);
            }
            cfg_badge(ui, &format!("{} icons", st.icons), MUTED);
            cfg_badge(ui, &format!("{} loose files", st.files), MUTED);
            for (n, label) in [
                (st.scripts, "scripts"),
                (st.adb, "adb"),
                (st.materials, "materials"),
                (st.entities, "entities"),
            ] {
                if n > 0 {
                    cfg_badge(ui, &format!("{n} {label}"), MUTED);
                }
            }
            if st.packed > 0 {
                cfg_badge(ui, &format!("{} packed textures", st.packed), MUTED);
            }
            if st.audio > 0 {
                cfg_badge(ui, &format!("{} audio", st.audio), MUTED);
            }
            if st.identical > 0 {
                cfg_badge(
                    ui,
                    &format!("{} identical duplicates", st.identical),
                    SUCCESS,
                );
            }
            if st.duplicate_ids > 0 {
                cfg_badge(ui, &format!("{} duplicate ids", st.duplicate_ids), WARNING);
            }
            if st.auto_merged_items > 0 {
                cfg_badge(
                    ui,
                    &format!("{} items auto-merged", st.auto_merged_items),
                    SUCCESS,
                );
            }
            let adb_auto: usize = self.merge.plan_cache.as_ref().map_or_else(
                || plan.adb_diffs.iter().map(mm::AdbFileDiff::auto_count).sum(),
                |cache| cache.adb_auto,
            );
            if adb_auto > 0 {
                cfg_badge(
                    ui,
                    &format!("{adb_auto} .adb entries auto-merged vs vanilla"),
                    SUCCESS,
                );
            }
            let detail_auto: usize = plan
                .xml_diffs
                .iter()
                .chain(plan.lua_diffs.iter())
                .map(mm::AdbFileDiff::auto_count)
                .sum();
            if detail_auto > 0 {
                cfg_badge(
                    ui,
                    &format!("{detail_auto} XML/Lua entries auto-merged vs vanilla"),
                    SUCCESS,
                );
            }
            if plan.conflicts.is_empty() {
                cfg_badge(ui, "no conflicts", SUCCESS);
            } else if unresolved == 0 {
                cfg_badge(ui, "all conflicts resolved", SUCCESS);
            } else {
                cfg_badge(
                    ui,
                    &format!("{unresolved} of {} to resolve", plan.conflicts.len()),
                    CFG_RED,
                );
            }
        });
        if !plan.loc_fallback.is_empty() {
            ui.add_space(4.0);
            let total: usize = plan.loc_fallback.iter().map(|f| f.filled.len()).sum();
            egui::CollapsingHeader::new(
                egui::RichText::new(format!(
                    "Localization fallback fill: {total} key(s) filled (copied text, not translations)"
                ))
                .color(WARNING),
            )
            .id_salt("merge_loc_fallback_filled")
            .show(ui, |ui| {
                for fill in &plan.loc_fallback {
                    muted_small(
                        ui,
                        format!(
                            "{}: {} filled",
                            fill.language.name(),
                            fill.filled.len()
                        ),
                    );
                    for (key, from) in fill.filled.iter().take(50) {
                        muted_small(ui, format!("• {key} ← {}", from.name()));
                    }
                    if fill.filled.len() > 50 {
                        muted_small(
                            ui,
                            format!("…and {} more (all in merge-provenance.txt)", fill.filled.len() - 50),
                        );
                    }
                }
            });
        }
        if !plan.warnings.is_empty() {
            ui.add_space(4.0);
            egui::CollapsingHeader::new(
                egui::RichText::new(format!("⚠ {} warning(s)", plan.warnings.len())).color(WARNING),
            )
            .id_salt("merge_mods_warnings")
            .show(ui, |ui| {
                // Hardcoded-path warnings render structured
                // below (with their override button); their
                // plain form is already in `warnings` for
                // provenance, so skip it here.
                for w in &plan.warnings {
                    if !plan.lua_path_warnings.iter().any(|lw| &lw.message == w) {
                        muted_small(ui, format!("• {w}"));
                    }
                }
                for warning in &plan.lua_path_warnings {
                    self.merge_lua_path_warning_ui(ui, warning);
                }
                if ui.small_button("Open Conflict Checker").clicked() {
                    self.navigate(Page::Conflicts);
                }
            });
        }

        // ── bundle picks (whole row + connected parts) ─────────────
        if !plan.bundles.is_empty() {
            self.merge_bundles_ui(ui, plan, labels);
        }

        // ── 3. conflicts (git-diff style hunks) ─────────────────────
        if !plan.conflicts.is_empty()
            || !plan.adb_diffs.is_empty()
            || !plan.xml_diffs.is_empty()
            || !plan.lua_diffs.is_empty()
        {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("3 · Resolve").strong().color(ACCENT));
                muted_small(ui, "Green + wins, red − is dropped. Pick a line, or type your own value where allowed.");
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Take everything from:");
                for (mi, label) in labels.iter().enumerate() {
                    if small_hover_button(
                        ui,
                        label.as_str(),
                        "Resolve every open conflict with this mod's version",
                    ) {
                        for c in &plan.conflicts {
                            if !self.merge.mod_choices.contains_key(&c.key)
                                && !bundle_resolved.contains_key(&c.key)
                                && c.candidates.iter().any(|x| x.mod_index == mi)
                            {
                                self.set_mod_choice(c.key.clone(), Choice::Mod(mi));
                            }
                        }
                    }
                }
                if self.merge.plan_cache.as_ref().map_or_else(
                    || {
                        plan.conflicts
                            .iter()
                            .any(|c| c.kind() == ConflictKind::DuplicateId)
                    },
                    |cache| cache.has_duplicate_id,
                ) && special_hover_button(
                    ui,
                    "Keep both (all duplicate ids)",
                    "Keep every path's version; both load in game",
                ) {
                    for c in &plan.conflicts {
                        if c.kind() == ConflictKind::DuplicateId {
                            self.set_mod_choice(c.key.clone(), Choice::KeepBoth);
                        }
                    }
                }
                if special_hover_button(ui, "Collapse all", "Collapse every file/conflict entry") {
                    for c in &plan.conflicts {
                        self.merge.collapsed.insert(format!("{:?}", c.key));
                    }
                    for diff in plan
                        .adb_diffs
                        .iter()
                        .chain(plan.xml_diffs.iter())
                        .chain(plan.lua_diffs.iter())
                    {
                        self.merge.collapsed.insert(format!("diff:{}", diff.dest));
                    }
                    self.merge.ui_gen = self.merge.ui_gen.wrapping_add(1);
                }
                if special_hover_button(ui, "Expand all", "Expand every file/conflict entry") {
                    self.merge.collapsed.clear();
                    self.merge.ui_gen = self.merge.ui_gen.wrapping_add(1);
                }
                if special_hover_button(
                    ui,
                    "Reset",
                    "Forget all picks and path overrides (the merge-wide bundle default stays)",
                ) {
                    self.clear_mod_choices();
                    self.merge.mod_custom.clear();
                }
            });
            // .adb entries get the side-by-side 3-way view
            // (one column per mod, tokens coloured vs
            // vanilla); the rest keep diff hunks.
            let mut diff_index = 0;
            for (badge, diffs) in [
                ("Animation DB", &plan.adb_diffs),
                ("XML", &plan.xml_diffs),
                ("Lua", &plan.lua_diffs),
            ] {
                for diff in diffs {
                    self.merge_detail_diff_ui(
                        ui,
                        diff_index,
                        badge,
                        diff,
                        labels,
                        &plan.file_texts,
                    );
                    ui.add_space(6.0);
                    diff_index += 1;
                }
            }
            let other: Vec<&mm::Conflict> = match &self.merge.plan_cache {
                Some(cache) => cache
                    .other
                    .iter()
                    .filter_map(|&i| plan.conflicts.get(i))
                    .collect(),
                None => plan
                    .conflicts
                    .iter()
                    .filter(|c| c.kind() != ConflictKind::Adb)
                    .collect(),
            };
            if !other.is_empty() {
                // Flattened into the page scroll like the .adb
                // entries: a nested vscroll here sat at the
                // bottom of the card, so its clip was the
                // intersection with the page viewport and only
                // ~2 lines of the loose-file conflicts were
                // ever visible. Virtualized by page clip rect
                // + spacers; hunks render at natural height.
                let width = ui.available_width();
                let offsets: std::sync::Arc<Vec<f32>> = {
                    let cached = self.merge.plan_cache.as_ref().and_then(|cache| {
                        cache
                            .hunk_offsets
                            .as_ref()
                            .filter(|(bits, ui_gen, _)| {
                                *bits == width.to_bits() && *ui_gen == self.merge.ui_gen
                            })
                            .map(|(_, _, offsets)| std::sync::Arc::clone(offsets))
                    });
                    if let Some(offsets) = cached {
                        offsets
                    } else {
                        let offsets = cumulative_offsets(other.iter().map(|c| {
                            let key = format!("{:?}", c.key);
                            conflict_hunk_height(
                                c,
                                labels,
                                width,
                                self.merge.collapsed.contains(&key),
                                self.merge.editor_open.contains(&key),
                                bundle_defaults.contains_key(&c.key),
                            ) + 4.0
                        }));
                        let offsets = std::sync::Arc::new(offsets);
                        if let Some(cache) = &mut self.merge.plan_cache {
                            cache.hunk_offsets = Some((
                                width.to_bits(),
                                self.merge.ui_gen,
                                std::sync::Arc::clone(&offsets),
                            ));
                        }
                        offsets
                    }
                };
                flattened_rows(ui, width, &offsets, |ui, index| {
                    let conflict = other[index];
                    let bundle = bundle_defaults
                        .get(&conflict.key)
                        .map(|base| (*base, bundle_resolved.contains_key(&conflict.key)));
                    self.merge_conflict_hunk(ui, conflict, labels, &plan.file_texts, bundle);
                    ui.add_space(4.0);
                });
            }
        }

        // ── 4. merge ────────────────────────────────────────────────
        ui.add_space(8.0);
        ui.label(egui::RichText::new("4 · Merge").strong().color(ACCENT));
        ui.horizontal_wrapped(|ui| {
            // Empty is a legal transient while focused:
            // defaults reset only on focus loss, never while
            // the user is deleting/retyping.
            ui.label("Name:");
            let name_resp =
                ui.add(egui::TextEdit::singleline(&mut self.merge.mod_name).desired_width(200.0));
            if self.merge.mod_name.trim().is_empty() && !name_resp.has_focus() {
                self.merge.mod_name = "Merged Mod".into();
            }
            ui.label("Id:");
            let id_resp =
                ui.add(egui::TextEdit::singleline(&mut self.merge.mod_id).desired_width(200.0));
            if self.merge.mod_id.trim().is_empty() && !id_resp.has_focus() {
                self.merge.mod_id = generate_mod_id("merged_mod", 8);
            }
            if small_hover_button(ui, "↻", "New random id") {
                let base = self.merge.mod_name.clone();
                self.merge.mod_id = generate_mod_id(&base, 8);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Author:");
            ui.add(
                egui::TextEdit::singleline(&mut self.merge.mod_author)
                    .desired_width(160.0)
                    .hint_text("config user name"),
            );
            ui.label("Version:");
            ui.add(
                egui::TextEdit::singleline(&mut self.merge.mod_version)
                    .desired_width(70.0)
                    .hint_text("1.0"),
            );
            ui.label("Description:");
            ui.add(
                egui::TextEdit::singleline(&mut self.merge.mod_description)
                    .desired_width(260.0)
                    .hint_text("Merged from: …"),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Output folder:");
            ui.add(
                egui::TextEdit::singleline(&mut self.merge.mod_output_root)
                    .desired_width(320.0)
                    .hint_text("empty = install into the game's Mods/"),
            );
            if ui.button("Pick…").clicked()
                && let Some(dir) = pick_folder()
            {
                self.merge.mod_output_root = dir.display().to_string();
            }
            if !self.merge.mod_output_root.trim().is_empty() && ui.button("Clear").clicked() {
                self.merge.mod_output_root.clear();
            }
            muted_small(
                ui,
                "With an output folder the merged mod exports to <folder>/<id>/ and is not installed into the game.",
            );
        });
        let id = self.merge.mod_id.trim().to_owned();
        let output_root = self.merge.mod_output_root.trim().to_owned();
        let game_dir = self
            .forge
            .as_ref()
            .map(|f| f.user_config.game_dir.clone())
            .unwrap_or_default();
        // Folder-source: the bundle must not land inside
        // a source mod folder (that modifies an original).
        // Beside the sources is fine.
        let folder_problem: Option<String> = if self.merge.folder_mode && !output_root.is_empty() {
            let source_folders: Vec<PathBuf> = self
                .merge_pool()
                .iter()
                .filter(|m| self.merge.mod_plan_ids.contains(&m.id))
                .filter_map(|m| m.source_folder.clone())
                .collect();
            mm::folder_output_problem(&source_folders, std::path::Path::new(&output_root), &id)
        } else {
            None
        };
        // A chosen output folder replaces the install
        // collisions (loaded id, existing Mods/ folder)
        // with the destination checks: absent-or-empty,
        // outside the game.
        let problem: Option<String> = if !modforge_core::mods::mod_id_valid(&id) {
            Some("Id must be lowercase letters and underscores, starting with a letter.".into())
        } else if output_root.is_empty() && self.forge().mods.iter().any(|m| m.id == id) {
            Some("A loaded mod already uses this id.".into())
        } else if output_root.is_empty()
            && !game_dir.trim().is_empty()
            && modforge_core::paths::mod_folder(&game_dir, &id).exists()
        {
            Some("A mod folder with this id already exists.".into())
        } else if let Some(problem) = folder_problem {
            Some(problem)
        } else if !output_root.is_empty()
            && let Err(e) = modforge_core::services::merge_output_dest(
                &game_dir,
                std::path::Path::new(&output_root),
                &id,
            )
        {
            Some(e.to_string())
        } else if self.merge.mod_name.trim().is_empty() {
            Some("Give the merged mod a name.".into())
        } else if unresolved > 0 {
            Some(format!("{unresolved} conflict(s) still need a pick."))
        } else {
            None
        };
        ui.horizontal_wrapped(|ui| {
            let can = problem.is_none() && self.busy.is_none();
            if ui
                .add_enabled_ui(can, |ui| {
                    primary_button(
                        ui,
                        if !output_root.is_empty() {
                            "Merge into folder"
                        } else if self.merge.mod_plan_kind == MergePlanKind::Pak {
                            "Merge into single-pak mod"
                        } else {
                            "Merge into new mod"
                        },
                    )
                })
                .inner
                .clicked()
            {
                // Async build: the plan/picks stay until
                // the landing clears them on success.
                self.merge_mods_run();
            }
            // The check needs only a buildable merge: a
            // colliding id or non-empty output folder is
            // exactly what you may want findings before
            // fixing, so it does not share `problem`.
            let can_check = unresolved == 0
                && modforge_core::mods::mod_id_valid(&id)
                && !self.merge.mod_name.trim().is_empty()
                && self.busy.is_none();
            if ui
                .add_enabled(can_check, egui::Button::new("Check merged result"))
                .on_hover_text(
                    "Builds the merged mod, exports it to a scratch folder, runs the mod checker over what export would produce, then deletes the scratch. Nothing is installed and the output folder is not touched.",
                )
                .clicked()
            {
                self.merge_validate_run();
            }
            {
                if let Some(p) = &problem {
                    muted_small(ui, p.clone());
                } else if output_root.is_empty() {
                    muted_small(ui, "Creates the mod and exports it right away.");
                } else {
                    muted_small(
                        ui,
                        format!(
                            "Creates {}/{id}/ and exports there; not installed into the game.",
                            output_root.trim_end_matches(['/', '\\'])
                        ),
                    );
                }
            }
        });
        self.merge_validation_ui(ui, &id);
        // The plan is consumed by the build landing, not
        // here: cancelling or a stale landing must find
        // the plan and picks exactly as they were.
        false
    }

    /// Pre-export check findings, in the page where the
    /// merge happens — not a toast after export. A report
    /// for moved-on picks/selection/id says it is stale
    /// instead of showing findings for a merge that no
    /// longer exists.
    fn merge_validation_ui(&self, ui: &mut egui::Ui, id: &str) {
        let Some(validation) = &self.merge.validation else {
            return;
        };
        ui.add_space(6.0);
        if !validation.is_current(
            &self.merge.mod_plan_ids,
            self.merge.choices_rev,
            id,
            self.merge.mod_plan_kind,
        ) {
            muted_small(
                ui,
                "Merged-result check is stale (picks, selection or id changed) — run Check merged result again.",
            );
            return;
        }
        let report = &validation.report;
        let (errors, warnings, infos) = report.counts();
        ui.label(
            egui::RichText::new(format!(
                "Merged-result check: {errors} error(s), {warnings} warning(s), {infos} info"
            ))
            .strong()
            .color(if errors > 0 {
                DANGER
            } else if warnings > 0 {
                WARNING
            } else {
                SUCCESS
            }),
        );
        muted_small(
            ui,
            format!(
                "Checked what export would produce: {} pak(s), {} entries, {} table XML file(s); {} localisation key(s) referenced, {} defined. Conflicts with mods outside this selection are not covered — the Conflict Checker scans those.",
                report.paks,
                report.pak_entries,
                report.table_xml_checked,
                report.lang_keys_referenced,
                report.lang_keys_defined
            ),
        );
        // Findings are sorted/deduped by the checker.
        // Cap the rendered rows so a pathological merge
        // cannot make the page unusable; the count above
        // stays exact.
        const MAX_SHOWN: usize = 200;
        for finding in report.findings.iter().take(MAX_SHOWN) {
            let color = match finding.severity() {
                modforge_core::validate::Severity::Error => DANGER,
                modforge_core::validate::Severity::Warning => WARNING,
                modforge_core::validate::Severity::Info => MUTED,
            };
            ui.label(
                egui::RichText::new(format!(
                    "{} [{}] {} — {}",
                    finding.severity().name(),
                    finding.kind.name(),
                    finding.location(),
                    finding.message()
                ))
                .color(color)
                .small(),
            );
        }
        if report.findings.len() > MAX_SHOWN {
            muted_small(
                ui,
                format!(
                    "…and {} more finding(s); Check mod folder on the exported mod shows every entry.",
                    report.findings.len() - MAX_SHOWN
                ),
            );
        }
        for dep in &report.frameworks {
            muted_small(ui, format!("Merged mod depends on {}", dep.summary()));
        }
        if report.findings.is_empty() && report.frameworks.is_empty() {
            muted_small(ui, "No findings.");
        }
    }

    /// Bundle picks: item collisions where taking one
    /// mod's whole row can also default its connected
    /// parts (localization, icon set, related rows/files)
    /// to that mod. The preview lists every part winner
    /// vs loser before anything applies; parts are
    /// individually uncheckable, separate (third-mod)
    /// parts stay manual, and every defaulted conflict
    /// below can still be picked the other way explicitly
    /// — explicit picks always win over bundle defaults.
    fn merge_bundles_ui(&mut self, ui: &mut egui::Ui, plan: &mm::ModMergePlan, labels: &[String]) {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Bundle picks").strong().color(ACCENT));
            muted_small(
                ui,
                "Take a whole item row from one mod; optionally its connected text, icon \
                 and related rows follow as defaults. Uncheck a part to leave it manual, \
                 or pick any conflict below the other way — explicit picks always win.",
            );
        });
        for opp in &plan.bundles {
            let base = mm::bundle_base(opp, &self.merge.mod_choices);
            let take = mm::bundle_take(opp, &self.merge.mod_choices);
            filled_frame(TITLEBAR, 8.0, (10, 8)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    cfg_badge(ui, &opp.class, MUTED);
                    ui.label(egui::RichText::new(&opp.title).strong().color(ACCENT));
                    muted_small(ui, format!("{} · {}", opp.id, opp.path));
                    if let Some(base) = base {
                        let who = labels.get(base).map_or("?", String::as_str);
                        cfg_badge(
                            ui,
                            &format!(
                                "row from #{} {who}{}",
                                base + 1,
                                if take { " + bundle" } else { " only" }
                            ),
                            SUCCESS,
                        );
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    for candidate in &opp.candidates {
                        let mi = candidate.mod_index;
                        let who = labels.get(mi).map_or("?", String::as_str);
                        if ui
                            .radio(
                                base == Some(mi),
                                egui::RichText::new(format!(
                                    "Take whole row from #{} {who}",
                                    mi + 1
                                ))
                                .color(TEXT),
                            )
                            .clicked()
                            && base != Some(mi)
                        {
                            self.set_mod_choice(opp.key.clone(), Choice::Mod(mi));
                        }
                    }
                    if base.is_some()
                        && small_hover_button(
                            ui,
                            "Clear row pick",
                            "Forget the whole-row pick; per-attribute picks below stay",
                        )
                    {
                        self.remove_mod_choice(&opp.key);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let mut take_now = take;
                    let per_pick = matches!(
                        self.merge
                            .mod_choices
                            .get(&mm::ConflictKey::BundleTake(match &opp.key {
                                mm::ConflictKey::BundleBase(ikey) => ikey.clone(),
                                _ => String::new(),
                            })),
                        Some(Choice::BundleToggle(_))
                    );
                    if ui
                        .checkbox(
                            &mut take_now,
                            egui::RichText::new("take connected bundle (text, icon, related rows)")
                                .color(TEXT),
                        )
                        .on_hover_text(
                            "Defaults the connected conflicts to the row's mod. \
                             Unchecking a part below or picking a conflict explicitly \
                             overrides the bundle for that part.",
                        )
                        .changed()
                        && let mm::ConflictKey::BundleBase(ikey) = &opp.key
                    {
                        self.set_mod_choice(
                            mm::ConflictKey::BundleTake(ikey.clone()),
                            Choice::BundleToggle(take_now),
                        );
                    }
                    if !per_pick {
                        muted_small(ui, "(merge-wide default)");
                    }
                });
                if let Some(candidate) = base.and_then(|b| opp.candidate(b)) {
                    let counts = |status: mm::BundlePartStatus| {
                        candidate
                            .parts
                            .iter()
                            .filter(|p| p.kind != mm::BundlePartKind::Row && p.status == status)
                            .count()
                    };
                    muted_small(
                        ui,
                        format!(
                            "Preview: {} part(s) follow, {} carried, {} only in a loser \
                             (kept), {} separate conflict(s), {} missing.",
                            counts(mm::BundlePartStatus::Follows),
                            counts(mm::BundlePartStatus::Carried),
                            counts(mm::BundlePartStatus::LoserOnly),
                            counts(mm::BundlePartStatus::Separate),
                            counts(mm::BundlePartStatus::Missing),
                        ),
                    );
                    for part in &candidate.parts {
                        ui.horizontal_wrapped(|ui| {
                            if part.kind == mm::BundlePartKind::Row {
                                ui.label("•");
                            } else {
                                let mut checked =
                                    mm::bundle_part_checked(opp, part, &self.merge.mod_choices);
                                if ui
                                    .checkbox(&mut checked, "")
                                    .on_hover_text("Unchecked: this part stays a manual conflict")
                                    .changed()
                                    && let mm::ConflictKey::BundleBase(ikey) = &opp.key
                                {
                                    let key =
                                        mm::ConflictKey::BundlePart(ikey.clone(), part.id.clone());
                                    if checked {
                                        self.remove_mod_choice(&key);
                                    } else {
                                        self.set_mod_choice(key, Choice::BundleToggle(false));
                                    }
                                }
                            }
                            cfg_badge(ui, part.kind.name(), MUTED);
                            ui.label(egui::RichText::new(&part.label).color(TEXT).monospace());
                            cfg_badge(
                                ui,
                                part.status.name(),
                                match part.status {
                                    mm::BundlePartStatus::Follows => SUCCESS,
                                    mm::BundlePartStatus::Separate => CFG_RED,
                                    mm::BundlePartStatus::Missing
                                    | mm::BundlePartStatus::LoserOnly => WARNING,
                                    mm::BundlePartStatus::Carried => MUTED,
                                },
                            );
                            muted_small(ui, part.detail.clone());
                        });
                    }
                    for missing in &candidate.missing {
                        muted_small(ui, format!("missing: {missing}"));
                    }
                } else {
                    muted_small(
                        ui,
                        "Pick a row to preview its connected parts before applying.",
                    );
                }
            });
            ui.add_space(4.0);
        }
    }

    /// One hardcoded-path warning: the message, plus the
    /// opt-in per-warning force override when the script
    /// has an exact `mods/<old>/` path to rewrite (the
    /// replacement count is on the button; mentions and
    /// fragments stay warn-only).
    fn merge_lua_path_warning_ui(&mut self, ui: &mut egui::Ui, warning: &mm::LuaPathWarning) {
        muted_small(ui, format!("\u{2022} {}", warning.message));
        ui.horizontal_wrapped(|ui| {
            ui.add_space(14.0);
            if !warning.overridable() {
                muted_small(
                    ui,
                    format!(
                        "Warn-only \u{2014} no exact 'mods/{}/' path in one literal to rewrite.",
                        warning.old_id
                    ),
                );
                return;
            }
            let merged_id = self.merge.mod_id.trim().to_owned();
            if merged_id.eq_ignore_ascii_case(&warning.old_id) {
                muted_small(
                    ui,
                    "The merged id already matches this path, so nothing needs rewriting.",
                );
                return;
            }
            let target = if merged_id.is_empty() {
                "the merged mod's path (Id in step 4)".to_owned()
            } else {
                format!("mods/{merged_id}/")
            };
            let selected = self.merge.mod_choices.get(&warning.key)
                == Some(&Choice::ForceLuaPathOverride);
            if selected {
                ui.label(
                    egui::RichText::new(format!(
                        "\u{2713} Force override on: {} replacement(s) to {target} when merging",
                        warning.exact_paths
                    ))
                    .color(SUCCESS),
                );
                if small_hover_button(
                    ui,
                    "Undo",
                    "Ship this script unchanged instead (the warning stands)",
                ) {
                    self.remove_mod_choice(&warning.key);
                }
            } else if special_hover_button(
                ui,
                &format!(
                    "Force override to {target} ({} replacement(s))",
                    warning.exact_paths
                ),
                &format!(
                    "Rewrite the exact 'mods/{}/' path(s) in this script's string literals to the merged mod's path when merging. Other mentions, comments and code stay unchanged. Opt-in for this warning only.",
                    warning.old_id
                ),
            ) {
                self.set_mod_choice(warning.key.clone(), Choice::ForceLuaPathOverride);
            }
        });
    }

    /// Collapse/expand button at the end of a filename
    /// line; returns true when collapsed.
    fn merge_collapse_button(&mut self, ui: &mut egui::Ui, key: &str) -> bool {
        let collapsed = self.merge.collapsed.contains(key);
        let label = if collapsed { "▸" } else { "▾" };
        if ui
            .small_button(label)
            .on_hover_text(if collapsed { "Expand" } else { "Collapse" })
            .clicked()
        {
            if collapsed {
                self.merge.collapsed.remove(key);
            } else {
                self.merge.collapsed.insert(key.to_owned());
            }
            self.merge.ui_gen = self.merge.ui_gen.wrapping_add(1);
            return !collapsed;
        }
        collapsed
    }

    /// Collapsible manual merged-result editor for one
    /// pak-merge conflict (text-like entries only):
    /// collapsed by default, seeded from a candidate,
    /// ships verbatim via `execute_merge_custom`.
    fn pak_manual_editor(
        &mut self,
        ui: &mut egui::Ui,
        plan: &modforge_core::pak::MergePlan,
        key: &str,
        display: &str,
    ) {
        if !pak_entry_text_like(display) {
            return;
        }
        let state_key = format!("pak:{key}");
        let open = self.merge.editor_open.contains(&state_key);
        let has_manual = self.merge.pak_custom.contains_key(key);
        let seed_of = |source: usize| -> Option<String> {
            let path = plan.sources.get(source)?;
            let bytes = modforge_core::pak::read_entry(path, display).ok()??;
            String::from_utf8(bytes).ok()
        };
        ui.horizontal_wrapped(|ui| {
            if ui
                .small_button(if open {
                    "▾ Edit merged result"
                } else {
                    "▸ Edit merged result"
                })
                .on_hover_text(
                    "Write the merged entry yourself (glue code, hand-combined XML/Lua); ships exactly as written",
                )
                .clicked()
            {
                if open {
                    self.merge.editor_open.remove(&state_key);
                } else {
                    self.merge.editor_open.insert(state_key.clone());
                    if !self.merge.pak_editor_buf.contains_key(key)
                        && let Some(first) = plan.entries.get(key).and_then(|c| c.first())
                        && let Some(text) = seed_of(first.source)
                    {
                        self.merge.pak_editor_buf.insert(key.to_owned(), text);
                    }
                }
                self.merge.ui_gen = self.merge.ui_gen.wrapping_add(1);
            }
            if has_manual {
                cfg_badge(ui, "manual text", ACCENT);
                if ui.small_button("Clear manual text").clicked() {
                    self.merge.pak_custom.remove(key);
                    self.merge.pak_choices_gen =
                        self.merge.pak_choices_gen.wrapping_add(1);
                }
            }
        });
        if !open {
            return;
        }
        if let Some(candidates) = plan.entries.get(key)
            && candidates.len() > 1
        {
            ui.horizontal_wrapped(|ui| {
                muted_small(ui, "Start from:");
                for candidate in candidates {
                    let who = plan.sources[candidate.source].file_name().map_or_else(
                        || format!("source {}", candidate.source + 1),
                        |n| n.to_string_lossy().into_owned(),
                    );
                    if ui.small_button(who).clicked()
                        && let Some(text) = seed_of(candidate.source)
                    {
                        let is_new = !self.merge.pak_custom.contains_key(key);
                        self.merge
                            .pak_editor_buf
                            .insert(key.to_owned(), text.clone());
                        self.merge.pak_custom.insert(key.to_owned(), text);
                        if is_new {
                            self.merge.pak_choices_gen = self.merge.pak_choices_gen.wrapping_add(1);
                        }
                    }
                }
            });
        }
        let buf = self.merge.pak_editor_buf.entry(key.to_owned()).or_default();
        let resp = ui.add(
            egui::TextEdit::multiline(&mut *buf)
                .code_editor()
                .desired_rows(10)
                .desired_width(f32::INFINITY),
        );
        if resp.changed() {
            let is_new = !self.merge.pak_custom.contains_key(key);
            let text = buf.clone();
            self.merge.pak_custom.insert(key.to_owned(), text);
            if is_new {
                self.merge.pak_choices_gen = self.merge.pak_choices_gen.wrapping_add(1);
            }
        }
        let text = self
            .merge
            .pak_editor_buf
            .get(key)
            .cloned()
            .unwrap_or_default();
        if display.to_ascii_lowercase().ends_with(".lua") {
            for problem in modforge_core::lua::syntax_problems(&text) {
                ui.label(egui::RichText::new(format!("Lua {problem}")).color(WARNING));
            }
        }
        if display.to_ascii_lowercase().ends_with(".xml")
            && modforge_core::xml::parse(text.as_bytes()).is_none()
        {
            ui.label(egui::RichText::new("Does not parse as XML").color(WARNING));
        }
    }

    /// Collapsible manual merged-result editor for one
    /// file: collapsed by default (one button), seeded
    /// from the detailed-merge preview or first variant,
    /// edits become the file's Custom choice verbatim.
    fn merge_manual_editor(
        &mut self,
        ui: &mut egui::Ui,
        key: &mm::ConflictKey,
        dest: &str,
        seed: Option<&str>,
        variants: &[(usize, String)],
        labels: &[String],
    ) {
        let state_key = format!("{key:?}");
        let open = self.merge.editor_open.contains(&state_key);
        let has_manual = matches!(self.merge.mod_choices.get(key), Some(Choice::Custom(_)));
        ui.horizontal_wrapped(|ui| {
            if ui
                .small_button(if open {
                    "▾ Edit merged result"
                } else {
                    "▸ Edit merged result"
                })
                .on_hover_text(
                    "Write the merged file yourself (glue code, hand-combined XML/Lua); ships exactly as written",
                )
                .clicked()
            {
                if open {
                    self.merge.editor_open.remove(&state_key);
                } else {
                    self.merge.editor_open.insert(state_key.clone());
                    // Seed once from preview/variant.
                    self.merge
                        .mod_custom
                        .entry(key.clone())
                        .or_insert_with(|| seed.unwrap_or_default().to_owned());
                }
                self.merge.ui_gen = self.merge.ui_gen.wrapping_add(1);
            }
            if has_manual {
                cfg_badge(ui, "manual text", ACCENT);
                if ui.small_button("Clear manual text").clicked() {
                    self.remove_mod_choice(key);
                }
            }
        });
        if !open {
            return;
        }
        if variants.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                muted_small(ui, "Start from:");
                for (mi, text) in variants {
                    let who = labels.get(*mi).map_or("?", String::as_str);
                    if ui.small_button(who).clicked() {
                        self.merge.mod_custom.insert(key.clone(), text.clone());
                        self.set_mod_choice(key.clone(), Choice::Custom(text.clone()));
                    }
                }
                if let Some(preview) = seed
                    && ui.small_button("detailed merge").clicked()
                {
                    self.merge
                        .mod_custom
                        .insert(key.clone(), preview.to_owned());
                    self.set_mod_choice(key.clone(), Choice::Custom(preview.to_owned()));
                }
            });
        }
        let buf = self.merge.mod_custom.entry(key.clone()).or_default();
        let resp = ui.add(
            egui::TextEdit::multiline(&mut *buf)
                .code_editor()
                .desired_rows(10)
                .desired_width(f32::INFINITY),
        );
        if resp.changed() {
            let text = buf.clone();
            self.set_mod_choice(key.clone(), Choice::Custom(text));
        }
        // Validation shown live; broken text still ships
        // only with the build warning naming it.
        let text = self.merge.mod_custom.get(key).cloned().unwrap_or_default();
        if dest.to_ascii_lowercase().ends_with(".lua") {
            for problem in modforge_core::lua::syntax_problems(&text) {
                ui.label(egui::RichText::new(format!("Lua {problem}")).color(WARNING));
            }
        }
        if dest.to_ascii_lowercase().ends_with(".xml")
            && modforge_core::xml::parse(text.as_bytes()).is_none()
        {
            // A sibling-row fragment is valid manual text:
            // duplicate-id rows ship as rows, a file wraps
            // into its table document. Only genuinely
            // broken text warns, with the parse error.
            match modforge_core::xml::parse_fragment(&text) {
                Ok(rows) => {
                    ui.label(
                        egui::RichText::new(format!(
                            "Row fragment: {} element(s), no single root — accepted",
                            rows.len()
                        ))
                        .color(SUCCESS),
                    );
                }
                Err(e) => {
                    ui.label(
                        egui::RichText::new(format!("Does not parse as XML or row fragment: {e}"))
                            .color(WARNING),
                    );
                }
            }
        }
    }

    /// Side-by-side 3-way view for one smart-merged `.adb`:
    /// one column per mod (tokens coloured against vanilla,
    /// no vanilla column), per differing
    /// fragment/attribute entry. Auto-merged entries (only
    /// one distinct change vs vanilla) are counted and can be
    /// listed/overridden; conflicts need a Keep pick.
    fn merge_detail_diff_ui(
        &mut self,
        ui: &mut egui::Ui,
        diff_index: usize,
        badge: &str,
        diff: &mm::AdbFileDiff,
        labels: &[String],
        file_texts: &[mm::FileText],
    ) {
        let collapse_key = format!("diff:{}", diff.dest);
        let mut collapsed = self.merge.collapsed.contains(&collapse_key);
        filled_frame(TITLEBAR, 8.0, (10, 8)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                cfg_badge(ui, badge, ACCENT);
                ui.label(
                    egui::RichText::new(&diff.dest)
                        .strong()
                        .color(ACCENT)
                        .monospace(),
                );
                if diff.vanilla_found {
                    cfg_badge(ui, "vanilla base found", SUCCESS);
                } else {
                    cfg_badge(ui, "no vanilla copy found", WARNING);
                }
                let (auto_count, conflict_count) = self
                    .merge
                    .plan_cache
                    .as_ref()
                    .and_then(|cache| cache.diffs.get(diff_index))
                    .map_or_else(
                        || (diff.auto_count(), diff.conflict_count()),
                        |cache| (cache.auto, cache.conflicts),
                    );
                cfg_badge(ui, &format!("{auto_count} auto-merged"), SUCCESS);
                if conflict_count > 0 {
                    cfg_badge(ui, &format!("{conflict_count} conflict(s)"), CFG_RED);
                }
                cfg_badge(ui, &format!("{} agreed", diff.agreed), MUTED);
                if diff.identical_to_vanilla {
                    cfg_badge(ui, "identical to vanilla — changes nothing", WARNING);
                }
                collapsed = self.merge_collapse_button(ui, &collapse_key);
            });
            let file_key = mm::ConflictKey::File(diff.dest.to_ascii_lowercase());
            let seed = diff.preview.as_deref().or_else(|| {
                file_texts
                    .iter()
                    .find(|t| t.dest.eq_ignore_ascii_case(&diff.dest))
                    .and_then(|t| t.variants.first())
                    .map(|(_, text)| text.as_str())
            });
            let variants: &[(usize, String)] = file_texts
                .iter()
                .find(|t| t.dest.eq_ignore_ascii_case(&diff.dest))
                .map_or(&[], |t| t.variants.as_slice());
            self.merge_manual_editor(ui, &file_key, &diff.dest, seed, variants, labels);
            if collapsed {
                return;
            }
            muted_label(
                ui,
                if diff.vanilla_found {
                    "Vanilla is the base (no vanilla column — tokens are coloured \
                     against it): grey unchanged, green added, red deleted, blue \
                     changed (old\u{2192}new). Entries identical to vanilla never \
                     conflict, a change only one mod made is auto-taken, distinct \
                     changes from several mods need a pick. The page scrolls as a \
                     whole; shift+scroll moves the columns sideways."
                } else {
                    "No vanilla copy in the game Data folder/paks, so entries compare \
                     mod against mod only and tokens stay grey. Set the game folder \
                     to get the 3-way view. The page scrolls as a whole; \
                     shift+scroll moves the columns sideways."
                },
            );
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.merge.adb_show_auto, "Show auto-merged entries");
                if small_hover_button(
                    ui,
                    "Accept all auto",
                    "Forget overrides on auto-merged entries of this file",
                ) {
                    for e in &diff.entries {
                        if matches!(e.status, AdbEntryStatus::AutoTaken(_)) {
                            self.remove_mod_choice(&e.key);
                        }
                    }
                }
                ui.label("Take this file from:");
                for (mi, label) in labels.iter().enumerate() {
                    if small_hover_button(
                        ui,
                        label.as_str(),
                        "Pick this mod's side for every entry of this file",
                    ) {
                        for e in &diff.entries {
                            if e.sides.iter().any(|side| side.mod_index == mi) {
                                self.set_mod_choice(e.key.clone(), Choice::Mod(mi));
                            }
                        }
                    }
                }
                if small_hover_button(ui, "Reset file picks", "Forget picks for this file") {
                    for e in &diff.entries {
                        self.remove_mod_choice(&e.key);
                    }
                }
            });
            let shown: std::sync::Arc<[usize]> = {
                let key = (self.merge.choices_gen, self.merge.adb_show_auto);
                let cached = self.merge.plan_cache.as_ref().and_then(|cache| {
                    cache.diffs.get(diff_index).and_then(|diff_cache| {
                        diff_cache
                            .shown
                            .as_ref()
                            .filter(|(cached_gen, show_auto, _)| (*cached_gen, *show_auto) == key)
                            .map(|(_, _, shown)| std::sync::Arc::clone(shown))
                    })
                });
                if let Some(shown) = cached {
                    shown
                } else {
                    let shown: std::sync::Arc<[usize]> = diff
                        .entries
                        .iter()
                        .enumerate()
                        .filter(|(_, e)| {
                            e.status == AdbEntryStatus::Conflict
                                || self.merge.adb_show_auto
                                || self.merge.mod_choices.contains_key(&e.key)
                        })
                        .map(|(i, _)| i)
                        .collect();
                    if let Some(diff_cache) = self
                        .merge
                        .plan_cache
                        .as_mut()
                        .and_then(|cache| cache.diffs.get_mut(diff_index))
                    {
                        diff_cache.shown = Some((key.0, key.1, std::sync::Arc::clone(&shown)));
                    }
                    shown
                }
            };
            if shown.is_empty() {
                muted_label(
                    ui,
                    "Nothing to pick here — every differing entry auto-merged against vanilla.",
                );
                return;
            }
            // Columns are fixed readable widths; a mod that
            // does not ship this file has no column, and one
            // identical to vanilla throughout is narrow.
            // Overflow scrolls sideways (shift+scroll or the
            // bottom scrollbar) instead of squishing.
            let columns: Vec<AdbColumn> = self
                .merge
                .plan_cache
                .as_ref()
                .and_then(|cache| cache.diffs.get(diff_index))
                .map_or_else(
                    || adb_columns(diff, labels.len()),
                    |cache| {
                        cache
                            .columns
                            .iter()
                            .map(|&(mod_index, width)| AdbColumn { mod_index, width })
                            .collect()
                    },
                );
            let total_width: f32 = columns.iter().map(|c| c.width).sum::<f32>()
                + ADB_COL_GAP * columns.len().saturating_sub(1) as f32;
            // Flattened virtualization: NO nested vertical
            // scroll. The old ScrollArea::both box sat inside
            // the page scroll, so its clip was the intersection
            // with the page viewport — when the box started
            // near the fold only its top lines were ever
            // visible and the wheel scrolled the inner box
            // instead of bringing the rest into view. Now the
            // entry list is as tall as its content, the page
            // scrolls as a whole, only rows near the page
            // viewport render (spacers stand in for the rest),
            // and a horizontal-only scroll area (full content
            // height) handles sideways column overflow; its
            // scrollbar sticks to the visible bottom.
            // Per-entry heights cached in the plan cache,
            // filled lazily for shown entries only: the old
            // key hashed every shown title/summary/label per
            // frame, which was itself the rescan it cached.
            let heights: Vec<f32> = shown
                .iter()
                .map(|&i| {
                    let cached = self
                        .merge
                        .plan_cache
                        .as_ref()
                        .and_then(|cache| cache.diffs.get(diff_index))
                        .and_then(|diff_cache| diff_cache.heights.get(i).copied().flatten());
                    if let Some(height) = cached {
                        height
                    } else {
                        let height = adb_entry_height(
                            &diff.entries[i],
                            &columns,
                            labels,
                            &mut |vanilla: Option<&str>, side: &mm::AdbSide, width: f32| {
                                ui.fonts_mut(|fonts| {
                                    fonts.layout_job(adb_token_job(vanilla, side, width))
                                })
                                .size()
                                .y
                            },
                        );
                        if let Some(slot) = self
                            .merge
                            .plan_cache
                            .as_mut()
                            .and_then(|cache| cache.diffs.get_mut(diff_index))
                            .and_then(|diff_cache| diff_cache.heights.get_mut(i))
                        {
                            *slot = Some(height);
                        }
                        height
                    }
                })
                .collect();
            let offsets = cumulative_offsets(heights.iter().copied());
            let total_height = offsets.last().copied().unwrap_or(0.0);
            egui::ScrollArea::horizontal()
                .id_salt(format!("adb_diff_{}", diff.dest))
                .auto_shrink([false, false])
                .min_scrolled_height(total_height)
                .max_height(total_height)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .show(ui, |ui| {
                    ui.set_width(total_width);
                    ui.set_height(total_height);
                    flattened_rows(ui, total_width, &offsets, |ui, row| {
                        // Natural height: wrapped tokens are
                        // never clipped to the estimate.
                        let entry = &diff.entries[shown[row]];
                        self.merge_adb_entry_row(ui, entry, diff.vanilla_found, labels, &columns);
                    });
                });
        });
    }

    fn merge_adb_entry_row(
        &mut self,
        ui: &mut egui::Ui,
        entry: &mm::AdbEntryDiff,
        vanilla_found: bool,
        labels: &[String],
        columns: &[AdbColumn],
    ) {
        let choice = self.merge.mod_choices.get(&entry.key).cloned();
        ui.horizontal_wrapped(|ui| {
            match entry.status {
                AdbEntryStatus::AutoTaken(mi) => {
                    let who = labels.get(mi).map_or("?", String::as_str);
                    cfg_badge(ui, &format!("auto: {who}"), SUCCESS);
                }
                AdbEntryStatus::Conflict => {
                    if choice.is_some() {
                        cfg_badge(ui, "resolved", SUCCESS);
                    } else {
                        cfg_badge(ui, "pick one", CFG_RED);
                    }
                }
            }
            if entry
                .sides
                .iter()
                .any(|side| side.change == AdbChange::Removed)
            {
                cfg_badge(ui, "deletion", CFG_RED);
            } else if columns.iter().any(|column| {
                !entry
                    .sides
                    .iter()
                    .any(|side| side.mod_index == column.mod_index)
            }) {
                cfg_badge(ui, "absent in a mod", WARNING);
            }
            ui.label(
                egui::RichText::new(&entry.title)
                    .strong()
                    .color(ACCENT)
                    .monospace()
                    .size(14.0),
            );
        });
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = ADB_COL_GAP;
            for column in columns {
                // Selected side gets a green tint + stroke so
                // the current pick reads at a glance.
                let mi = column.mod_index;
                let selected = choice == Some(Choice::Mod(mi))
                    || (choice.is_none() && entry.status == AdbEntryStatus::AutoTaken(mi));
                let (fill, stroke) = if selected {
                    (
                        egui::Color32::from_rgba_unmultiplied(80, 220, 120, 22),
                        egui::Stroke::new(1.0, SUCCESS),
                    )
                } else {
                    (
                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 8),
                        egui::Stroke::NONE,
                    )
                };
                egui::Frame::new()
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        // Frame content inherits the
                        // horizontal_top layout: without a
                        // vertical child, wrap mode is Extend
                        // (token job max_width = infinity, one
                        // clipped line) and header/radio/tokens
                        // lay out in a single row.
                        ui.vertical(|ui| {
                            ui.set_width(column.width - 16.0);
                            ui.set_max_width(column.width - 16.0);
                            self.merge_adb_cell(
                                ui,
                                entry,
                                vanilla_found,
                                labels,
                                column,
                                choice.as_ref(),
                            );
                        });
                    });
            }
        });
        ui.separator();
    }

    /// One cell of the `.adb` side-by-side row: one mod's
    /// side of the entry, tokens coloured against vanilla.
    fn merge_adb_cell(
        &mut self,
        ui: &mut egui::Ui,
        entry: &mm::AdbEntryDiff,
        _vanilla_found: bool,
        labels: &[String],
        column: &AdbColumn,
        choice: Option<&Choice>,
    ) {
        let mi = column.mod_index;
        let label = labels.get(mi).map_or("?", String::as_str);
        let side = entry.sides.iter().find(|side| side.mod_index == mi);
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(label).strong().size(14.0).color(TEXT));
            match side {
                Some(side) => {
                    let color = match side.change {
                        AdbChange::Unchanged => MUTED,
                        AdbChange::Changed => ACCENT,
                        AdbChange::Added => SUCCESS,
                        AdbChange::Removed => CFG_RED,
                        AdbChange::Unknown => WARNING,
                    };
                    cfg_badge(ui, side.change.name(), color);
                }
                None => cfg_badge(ui, "absent", WARNING),
            }
        });
        let Some(side) = side else {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(adb_absent_note(label))
                        .size(13.0)
                        .color(WARNING),
                )
                .wrap_mode(egui::TextWrapMode::Wrap),
            );
            return;
        };
        let selected = choice == Some(&Choice::Mod(mi))
            || (choice.is_none() && entry.status == AdbEntryStatus::AutoTaken(mi));
        if ui
            .radio(selected, egui::RichText::new("Keep").size(14.0))
            .clicked()
        {
            self.set_mod_choice(entry.key.clone(), Choice::Mod(mi));
        }
        if side.change == AdbChange::Unchanged {
            // Collapsed: repeating the grey vanilla tokens in
            // every unchanged column was the squish.
            muted_label(ui, "= same as vanilla");
            return;
        }
        // Removed sides render the deleted vanilla tokens in
        // red (see adb_diff_segments); no separate note.
        ui.add(
            egui::Label::new(adb_token_job(entry.vanilla.as_deref(), side, column.width))
                .wrap_mode(egui::TextWrapMode::Wrap),
        );
    }

    fn merge_conflict_hunk(
        &mut self,
        ui: &mut egui::Ui,
        c: &mm::Conflict,
        labels: &[String],
        file_texts: &[mm::FileText],
        // (bundle base mod, default currently resolves
        // this conflict) when a bundle pick defaults it.
        bundle: Option<(usize, bool)>,
    ) {
        let current = self.merge.mod_choices.get(&c.key).cloned();
        let bundle_resolved = bundle.is_some_and(|(_, resolved)| resolved);
        filled_frame(TITLEBAR, 8.0, (10, 8)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let collapse_key = format!("{:?}", c.key);
            let mut collapsed = false;
            ui.horizontal_wrapped(|ui| {
                Self::merge_conflict_header(
                    ui,
                    c,
                    current.is_some() || bundle_resolved,
                    bundle_resolved,
                );
                collapsed = self.merge_collapse_button(ui, &collapse_key);
            });
            if collapsed {
                return;
            }
            if let Some((base, _)) = bundle {
                let who = labels.get(base).map_or("?", String::as_str);
                muted_small(
                    ui,
                    if bundle_resolved {
                        format!(
                            "Defaulted by the bundle pick from #{} {who} — pick another \
                             line to override it explicitly.",
                            base + 1
                        )
                    } else {
                        format!(
                            "A bundle pick defaults this to #{} {who}; your explicit \
                             pick overrides it.",
                            base + 1
                        )
                    },
                );
            }
            self.merge_conflict_duplicate_id_row(ui, c, current.as_ref());
            self.merge_conflict_file_strategy_row(ui, c, current.as_ref());
            for cand in &c.candidates {
                self.merge_conflict_candidate_row(
                    ui,
                    c,
                    cand,
                    current.as_ref(),
                    labels,
                    bundle.filter(|_| bundle_resolved).map(|(base, _)| base),
                );
            }
            self.merge_conflict_custom_row(ui, c, current.as_ref());
            if c.kind() == ConflictKind::DuplicateId {
                // Manual merged row: seeded from a candidate,
                // ships as the single resulting row.
                let seed = c.variants.first().map(|(_, text)| text.as_str());
                self.merge_manual_editor(ui, &c.key, "row.xml", seed, &c.variants, labels);
            }
            if c.kind() == ConflictKind::File && !c.context.contains("texture") {
                let variants: &[(usize, String)] = file_texts
                    .iter()
                    .find(|t| mm::ConflictKey::File(t.key.clone()) == c.key)
                    .map_or(&[], |t| t.variants.as_slice());
                let seed = variants.first().map(|(_, text)| text.as_str());
                self.merge_manual_editor(ui, &c.key, &c.title, seed, variants, labels);
            }
        });
    }

    /// Conflict title row: kind badge, title, context,
    /// resolved / pick-one badge.
    fn merge_conflict_header(
        ui: &mut egui::Ui,
        c: &mm::Conflict,
        resolved: bool,
        bundle_resolved: bool,
    ) {
        ui.horizontal_wrapped(|ui| {
            cfg_badge(
                ui,
                c.kind().name(),
                if matches!(c.kind(), ConflictKind::Config) {
                    ACCENT
                } else {
                    MUTED
                },
            );
            ui.label(
                egui::RichText::new(&c.title)
                    .strong()
                    .color(ACCENT)
                    .monospace(),
            );
            muted_small(ui, c.context.clone());
            if bundle_resolved {
                cfg_badge(ui, "resolved by bundle", SUCCESS);
            } else if resolved {
                cfg_badge(ui, "resolved", SUCCESS);
            } else {
                cfg_badge(ui, "pick one", CFG_RED);
            }
        });
    }

    /// Duplicate-id conflicts only: keep both paths, or
    /// fall through to the per-mod candidates below.
    fn merge_conflict_duplicate_id_row(
        &mut self,
        ui: &mut egui::Ui,
        c: &mm::Conflict,
        current: Option<&Choice>,
    ) {
        if c.kind() == ConflictKind::DuplicateId {
            let selected = current == Some(&Choice::KeepBoth);
            if ui
                .radio(selected, "Keep both paths (both load in game)")
                .clicked()
            {
                self.set_mod_choice(c.key.clone(), Choice::KeepBoth);
            }
            muted_small(ui, "…or keep only one mod's version:");
        }
    }

    /// File conflicts only: automated per-file strategies.
    fn merge_conflict_file_strategy_row(
        &mut self,
        ui: &mut egui::Ui,
        c: &mm::Conflict,
        current: Option<&Choice>,
    ) {
        if c.kind() == ConflictKind::File && c.context.contains("texture") {
            // Textures are not loose files: no automated
            // strategy, the user picks the superior version.
            muted_small(
                ui,
                "Texture — pick which version wins below; loose-file strategies don't apply.",
            );
        } else if c.kind() == ConflictKind::File {
            ui.horizontal_wrapped(|ui| {
                muted_small(ui, "…or automated for this file:");
                for strategy in [
                    LooseStrategy::Whatever,
                    LooseStrategy::KeepAll,
                    LooseStrategy::SumBy,
                ] {
                    if ui
                        .radio(
                            current == Some(&Choice::Loose(strategy)),
                            egui::RichText::new(strategy.name()).color(TEXT),
                        )
                        .clicked()
                    {
                        self.set_mod_choice(c.key.clone(), Choice::Loose(strategy));
                    }
                }
            });
        }
    }

    /// One candidate version: Keep radio and the
    /// +/- coloured value.
    fn merge_conflict_candidate_row(
        &mut self,
        ui: &mut egui::Ui,
        c: &mm::Conflict,
        cand: &mm::Candidate,
        current: Option<&Choice>,
        labels: &[String],
        // Bundle base defaulting this conflict, when no
        // explicit pick overrides it.
        bundle_base: Option<usize>,
    ) {
        let selected = current == Some(&Choice::Mod(cand.mod_index))
            || (current.is_none() && bundle_base == Some(cand.mod_index));
        let (sign, color, fill) = if selected {
            (
                "+",
                SUCCESS,
                egui::Color32::from_rgba_unmultiplied(80, 220, 120, 26),
            )
        } else {
            (
                "−",
                CFG_RED,
                egui::Color32::from_rgba_unmultiplied(255, 60, 60, 24),
            )
        };
        filled_frame(fill, 4.0, (6, 3)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let keep = if current.is_none() && bundle_base == Some(cand.mod_index) {
                    "Keep (bundle)"
                } else {
                    "Keep"
                };
                if ui.radio(selected, keep).clicked() {
                    self.set_mod_choice(c.key.clone(), Choice::Mod(cand.mod_index));
                }
                let who = labels.get(cand.mod_index).map_or("?", String::as_str);
                ui.label(
                    egui::RichText::new(format!("{sign} {who}: {}", cand.value))
                        .color(color)
                        .monospace(),
                );
            });
        });
    }

    /// Editable conflicts only: custom-value radio and
    /// text field.
    fn merge_conflict_custom_row(
        &mut self,
        ui: &mut egui::Ui,
        c: &mm::Conflict,
        current: Option<&Choice>,
    ) {
        if c.editable {
            let is_custom = matches!(current, Some(&Choice::Custom(_)));
            ui.horizontal_wrapped(|ui| {
                if ui.radio(is_custom, "Custom").clicked() && !is_custom {
                    let seed = self
                        .merge
                        .mod_custom
                        .get(&c.key)
                        .cloned()
                        .or_else(|| c.candidates.first().map(|x| x.value.clone()))
                        .unwrap_or_default();
                    self.merge.mod_custom.insert(c.key.clone(), seed.clone());
                    self.set_mod_choice(c.key.clone(), Choice::Custom(seed));
                }
                let buf = self.merge.mod_custom.entry(c.key.clone()).or_default();
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut *buf)
                        .hint_text("your own value")
                        .desired_width(260.0),
                );
                if resp.changed() {
                    let text = buf.clone();
                    if text.is_empty() {
                        self.remove_mod_choice(&c.key);
                    } else {
                        self.set_mod_choice(c.key.clone(), Choice::Custom(text));
                    }
                }
            });
        }
    }

    pub(super) fn merge_page(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            &self.t("ui_merge"),
            "Merge mods or paks; conflicts are picked, never silently dropped.",
        );
        self.merge_mods_section(ui);
        ui.add_space(12.0);
        ui.label(egui::RichText::new("Merge .pak files").strong().size(16.0));
        muted_label(ui, "Merge several .pak files into one. Identical duplicates merge automatically; entries with different content are conflicts you resolve by picking the winning source.");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Add paks…").clicked()
                && let Some(files) = rfd::FileDialog::new()
                    .add_filter("Pak", &["pak", "zip"])
                    .pick_files()
            {
                self.merge_add_sources(files);
            }
            if ui.button("Add folder…").clicked()
                && let Some(dir) = pick_folder()
            {
                // Recursive walk can be slow on big/network
                // folders: scan on a worker, not in the frame.
                self.spawn_job("ui_loading", move |tx| {
                    let mut files = Vec::new();
                    modforge_core::pak::collect_files(&dir, &mut files);
                    files.retain(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak")));
                    files.sort();
                    let _ = tx.send(JobMsg::MergeSourcesFound(files));
                });
            }
            if ui.button("Clear").clicked() {
                // Pak section only: resetting all of MergeState
                // also wiped the mod-merge selection/plan above.
                self.merge.sources.clear();
                self.merge.plan = None;
                self.merge.choices.clear();
                self.merge.pak_offsets = None;
                self.merge.pak_unresolved = None;
                self.merge.output.clear();
            }
        });
        let mut remove: Option<usize> = None;
        for (i, source) in self.merge.sources.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("{}. {}", i + 1, source.display()));
                if icon_small_button(ui, "✕", "Remove source folder") {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.merge.sources.remove(i);
            self.merge.plan = None;
            self.merge.choices.clear();
            self.merge.pak_custom.clear();
            self.merge.pak_editor_buf.clear();
            self.merge.pak_offsets = None;
            self.merge.pak_unresolved = None;
        }
        if self.merge.sources.len() >= 2
            && ui
                .add_enabled(self.busy.is_none(), egui::Button::new("Analyze"))
                .clicked()
        {
            // plan_merge reads every entry of every source pak:
            // worker thread, result via JobMsg::MergePlanDone.
            let sources = self.merge.sources.clone();
            let sink = self.begin_labelled_job(MergeJobKind::PakAnalyze, sources.len());
            let spawned = self.spawn_job("ui_loading", move |tx| {
                let result =
                    modforge_core::pak::plan_merge_progress(&sources, Some(&sink)).map(Box::new);
                let _ = tx.send(JobMsg::MergePlanDone(result));
            });
            if !spawned {
                self.merge.job = None;
            }
        }
        if matches!(
            self.merge.job.as_ref().map(|job| job.kind),
            Some(MergeJobKind::PakAnalyze | MergeJobKind::PakMerge)
        ) {
            self.merge_job_progress_ui(ui);
        }
        // Take the plan so rendering needs no clones; restored at
        // the end of the page. Conflict keys borrow from it.
        let Some(plan) = self.merge.plan.take() else {
            return;
        };
        let conflicts = plan.conflicts();
        ui.add_space(8.0);
        ui.label(format!(
            "{} entries, {} identical duplicate(s) auto-merged, {} conflict(s)",
            plan.entries.len(),
            plan.identical_duplicates(),
            conflicts.len()
        ));
        if !conflicts.is_empty() {
            ui.label(
                egui::RichText::new("Resolve conflicts — pick the winning source:")
                    .strong()
                    .color(WARNING),
            );
            // Flattened into the page scroll (nested vscroll
            // at the page bottom showed only ~2 lines);
            // virtualized by page clip rect + spacers.
            {
                let width = ui.available_width();
                let offsets: std::sync::Arc<Vec<f32>> = {
                    let cached =
                        self.merge
                            .pak_offsets
                            .as_ref()
                            .and_then(|(bits, ui_gen, offsets)| {
                                (*bits == width.to_bits() && *ui_gen == self.merge.ui_gen)
                                    .then(|| std::sync::Arc::clone(offsets))
                            });
                    if let Some(offsets) = cached {
                        offsets
                    } else {
                        let offsets = cumulative_offsets(conflicts.iter().map(|key| {
                            if self.merge.collapsed.contains(&format!("pak:{key}")) {
                                24.0
                            } else {
                                let display = plan.display_names.get(key).unwrap_or(key);
                                pak_conflict_height(display, plan.entries[key].len(), width)
                                    + pak_editor_height(
                                        display,
                                        self.merge.editor_open.contains(&format!("pak:{key}")),
                                    )
                            }
                        }));
                        let offsets = std::sync::Arc::new(offsets);
                        self.merge.pak_offsets = Some((
                            width.to_bits(),
                            self.merge.ui_gen,
                            std::sync::Arc::clone(&offsets),
                        ));
                        offsets
                    }
                };
                flattened_rows(ui, width, &offsets, |ui, index| {
                    let key = &conflicts[index];
                    let display = plan.display_names.get(key).unwrap_or(key);
                    let mut collapsed = false;
                    ui.horizontal_wrapped(|ui| {
                        ui.monospace(display.as_str());
                        collapsed = self.merge_collapse_button(ui, &format!("pak:{key}"));
                    });
                    if collapsed {
                        return;
                    }
                    ui.horizontal_wrapped(|ui| {
                        for candidate in &plan.entries[key] {
                            let source_name =
                                plan.sources[candidate.source].file_name().map_or_else(
                                    || {
                                        std::borrow::Cow::Owned(format!(
                                            "source {}",
                                            candidate.source + 1
                                        ))
                                    },
                                    |n| n.to_string_lossy(),
                                );
                            let selected = self.merge.choices.get(key.as_str())
                                == Some(&candidate.source)
                                && !self.merge.pak_custom.contains_key(key.as_str());
                            if ui
                                .selectable_label(
                                    selected,
                                    format!("{} ({} bytes)", source_name, candidate.size),
                                )
                                .clicked()
                            {
                                if self.merge.pak_custom.remove(key.as_str()).is_some() {
                                    self.merge.pak_choices_gen =
                                        self.merge.pak_choices_gen.wrapping_add(1);
                                }
                                if let Some(choice) = self.merge.choices.get_mut(key.as_str()) {
                                    *choice = candidate.source;
                                } else {
                                    self.merge.choices.insert(key.clone(), candidate.source);
                                    self.merge.pak_choices_gen =
                                        self.merge.pak_choices_gen.wrapping_add(1);
                                }
                            }
                        }
                    });
                    self.pak_manual_editor(ui, &plan, key, display);
                });
            }
        }
        let unresolved = match self.merge.pak_unresolved {
            Some((cached_gen, count)) if cached_gen == self.merge.pak_choices_gen => count,
            _ => {
                let count = conflicts
                    .iter()
                    .filter(|k| {
                        !self.merge.choices.contains_key(k.as_str())
                            && !self.merge.pak_custom.contains_key(k.as_str())
                    })
                    .count();
                self.merge.pak_unresolved = Some((self.merge.pak_choices_gen, count));
                count
            }
        };
        ui.horizontal(|ui| {
            ui.label("Output:");
            ui.add(egui::TextEdit::singleline(&mut self.merge.output).desired_width(380.0));
            if ui.button("Save as…").clicked()
                && let Some(f) = rfd::FileDialog::new()
                    .add_filter("Pak", &["pak"])
                    .set_file_name("merged.pak")
                    .save_file()
            {
                self.merge.output = f.display().to_string();
            }
        });
        let can_merge =
            unresolved == 0 && !self.merge.output.trim().is_empty() && self.busy.is_none();
        if ui
            .add_enabled(can_merge, egui::Button::new("Merge"))
            .clicked()
        {
            // Writing the merged pak (read-back verified) is
            // worker work; the plan moves into the job and a
            // fresh Analyze is needed afterwards, which also
            // keeps a stale plan from being merged twice.
            let dest = PathBuf::from(self.merge.output.trim());
            let choices = self.merge.choices.clone();
            let custom = self.merge.pak_custom.clone();
            let sink = self.begin_labelled_job(MergeJobKind::PakMerge, plan.sources.len());
            // busy was checked above, so spawn cannot refuse.
            self.spawn_job("ui_loading", move |tx| {
                let result = modforge_core::pak::execute_merge_custom_progress(
                    &plan,
                    &choices,
                    &custom,
                    &dest,
                    Some(&sink),
                );
                let _ = tx.send(JobMsg::MergeDone(dest, result));
            });
            return;
        } else if unresolved > 0 {
            ui.label(
                egui::RichText::new(format!("{unresolved} conflict(s) still unresolved"))
                    .color(WARNING),
            );
        }
        self.merge.plan = Some(plan);
    }
}

#[cfg(test)]
mod tests;
