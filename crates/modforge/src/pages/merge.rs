//! merge page.

use super::{
    card, cfg_badge, filled_frame, generate_mod_id, muted_label, muted_small, page_header,
    pick_folder, primary_button, small_hover_button, vscroll, App, GameRunningGate, JobMsg,
    MergeDiffCache, MergePlanCache, ModData, Modal, Page, PathBuf, ACCENT, CFG_RED, MUTED, SUCCESS,
    TEXT, TITLEBAR, WARNING,
};
use modforge_core::mod_merge::{
    self as mm, AdbChange, AdbEntryStatus, Choice, ConflictKind, LooseStrategy, MergeMeta,
    MergeOptions,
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
            let badge = side.map_or("", |side| side.change.label());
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

/// Rows intersecting `[view_min, view_max]` in content
/// coordinates, given cumulative row `offsets`
/// (`offsets.len() == rows + 1`). Flattened virtualization:
/// the page scrolls as a whole, only rows near the page
/// viewport render, spacers stand in for the rest.
fn visible_range(offsets: &[f32], view_min: f32, view_max: f32) -> (usize, usize) {
    let rows = offsets.len().saturating_sub(1);
    let first = offsets
        .partition_point(|&y| y < view_min)
        .saturating_sub(1)
        .min(rows);
    let last = offsets.partition_point(|&y| y < view_max).min(rows);
    (first, last.max(first))
}

/// Height estimate for one non-.adb conflict hunk (loose
/// files included) for flattened virtualization: header +
/// strategy/custom rows + one framed row per candidate,
/// wrapped at `width`. Visible hunks render at natural
/// height, so an estimate error only shifts spacers.
fn conflict_hunk_height(c: &mm::Conflict, labels: &[String], width: f32) -> f32 {
    let inner = (width - 36.0).max(120.0);
    let header_chars = c.kind.label().chars().count()
        + 1
        + c.title.chars().count()
        + 1
        + c.context.chars().count();
    let mut h = 16.0 + adb_wrapped_lines_chars(header_chars, inner, 7.5) as f32 * 22.0;
    if c.kind == ConflictKind::DuplicateId {
        h += 44.0;
    }
    if c.kind == ConflictKind::File {
        h += 26.0;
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

    /// Selected ids in explicit merge order, dropping any
    /// that are no longer loaded. This order is what
    /// analyze/build (and therefore *whatever*) resolve in.
    fn selected_mod_ids(&self) -> Vec<String> {
        self.forge
            .as_ref()
            .map(|f| {
                let loaded: std::collections::HashSet<&str> =
                    f.mods.iter().map(|m| m.id.as_str()).collect();
                self.merge
                    .mod_sel
                    .iter()
                    .filter(|id| loaded.contains(id.as_str()))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Pick a conflict winner; bump the choices generation
    /// only when the picked-key set grows, so custom-value
    /// keystrokes do not invalidate the unresolved/shown
    /// caches every frame.
    fn set_mod_choice(&mut self, key: mm::ConflictKey, choice: Choice) {
        if self.merge.mod_choices.insert(key, choice).is_none() {
            self.merge.choices_gen = self.merge.choices_gen.wrapping_add(1);
        }
    }
    fn remove_mod_choice(&mut self, key: &mm::ConflictKey) {
        if self.merge.mod_choices.remove(key).is_some() {
            self.merge.choices_gen = self.merge.choices_gen.wrapping_add(1);
        }
    }
    fn clear_mod_choices(&mut self) {
        if !self.merge.mod_choices.is_empty() {
            self.merge.mod_choices.clear();
            self.merge.choices_gen = self.merge.choices_gen.wrapping_add(1);
        }
    }

    fn merge_mods_reset_plan(&mut self) {
        self.merge.mod_plan = None;
        self.merge.mod_plan_ids.clear();
        self.clear_mod_choices();
        self.merge.mod_custom.clear();
        self.merge.adb_show_auto = false;
        self.merge.plan_cache = None;
    }

    fn merge_mods_analyze(&mut self) {
        let Some(game_dir) = self.game_dir_or_warn() else {
            return;
        };
        let ids = self.selected_mod_ids();
        let plan = {
            let forge = self.forge();
            let sel: Vec<&ModData> = ids
                .iter()
                .filter_map(|id| forge.mods.iter().find(|m| &m.id == id))
                .collect();
            mm::plan_with(
                &sel,
                &game_dir,
                MergeOptions {
                    loose: self.merge.loose_strategy,
                },
            )
        };
        // Labels/counts/columns once here, not per frame.
        let labels: std::sync::Arc<[String]> = {
            let forge = self.forge();
            ids.iter()
                .map(|id| {
                    forge
                        .mods
                        .iter()
                        .find(|m| &m.id == id)
                        .map_or_else(|| id.clone(), mod_title)
                })
                .collect()
        };
        let cache = MergePlanCache {
            adb_auto: plan.adb_diffs.iter().map(mm::AdbFileDiff::auto_count).sum(),
            has_duplicate_id: plan
                .conflicts
                .iter()
                .any(|c| c.kind == ConflictKind::DuplicateId),
            other: plan
                .conflicts
                .iter()
                .enumerate()
                .filter(|(_, c)| c.kind != ConflictKind::Adb)
                .map(|(i, _)| i)
                .collect(),
            diffs: plan
                .adb_diffs
                .iter()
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
        self.merge.plan_cache = Some(cache);
    }

    fn merge_mods_run(&mut self) -> bool {
        let Some(game_dir) = self.game_dir_or_warn() else {
            return false;
        };
        let ids = self.merge.mod_plan_ids.clone();
        let meta = MergeMeta {
            id: self.merge.mod_id.trim().to_owned(),
            name: self.merge.mod_name.trim().to_owned(),
            author: self.forge().user_config.user_name.clone(),
            version: "1.0".into(),
            created: modforge_core::util::today(),
        };
        let result = {
            let forge = self.forge();
            let sel: Vec<&ModData> = ids
                .iter()
                .filter_map(|id| forge.mods.iter().find(|m| &m.id == id))
                .collect();
            if sel.len() == ids.len() {
                mm::build_with(
                    &sel,
                    &game_dir,
                    &self.merge.mod_choices,
                    MergeOptions {
                        loose: self.merge.loose_strategy,
                    },
                    &meta,
                )
            } else {
                Err("A selected mod is no longer loaded. Analyze again.".to_owned())
            }
        };
        match result {
            Ok(out) => {
                let id = meta.id;
                let forge = self.forge_mut();
                forge.mods.push(out.data);
                let idx = forge.mods.len() - 1;
                self.mark_unexported(idx);
                self.merge.pending_copies = Some(super::PendingMergeCopies {
                    mod_id: id.clone(),
                    copies: out.copies,
                    provenance: out.provenance,
                });
                // Fresh state: no plan/conflicts/picks/selection
                // or name/id from the finished merge may linger
                // (pending_copies stays: the export needs it).
                self.merge_mods_reset_plan();
                self.merge.mod_sel.clear();
                self.merge.mod_id.clear();
                self.merge.mod_name.clear();
                self.success(format!(
                    "Merged into {id} — exporting it now. Pick mods to merge again."
                ));
                self.start_export(idx, GameRunningGate::Ask, super::IncompleteLoadGate::Refuse);
                true
            }
            Err(body) => {
                // Stale plan (a mod changed since Analyze) → refresh it.
                if body.contains("no longer loaded") {
                    self.merge_mods_reset_plan();
                }
                self.modal = Some(Modal::Message {
                    title: "Merge failed".into(),
                    body,
                });
                false
            }
        }
    }

    fn merge_mods_body(&mut self, ui: &mut egui::Ui) {
        muted_small(
            ui,
            "Combine loaded mods into one new mod. Whatever only one mod touches, or where \
             mods agree, merges on its own. Where they disagree you pick the winner per \
             key / attribute, like a git merge. Your original mods stay untouched.",
        );
        ui.add_space(6.0);
        if !self.forge.as_ref().is_some_and(|f| f.mods_loaded) {
            muted_label(ui, "Mods aren't loaded yet.");
            if ui.button("Load mods").clicked() && self.game_dir_or_warn().is_some() {
                self.rescan_mods_announcing(true);
            }
            return;
        }
        // Field access, not `self.forge()`: rows borrow the
        // mods while the selection (another field) mutates.
        let rows: Vec<ModRow> = self
            .forge
            .as_ref()
            .expect("forge loaded before pages render (ui gates on splash)")
            .mods
            .iter()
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
            })
            .collect();
        if rows.len() < 2 {
            muted_label(ui, "You need at least two loaded mods to merge.");
            return;
        }
        // Mods that disappeared (rescan/delete) drop out of the selection.
        // Rows borrow the forge's mods; the selection is
        // taken out so the row closures can mutate it
        // without cloning every id/title per frame.
        let mut mod_sel = std::mem::take(&mut self.merge.mod_sel);
        let row_ids: std::collections::HashSet<&str> = rows.iter().map(|r| r.id).collect();
        mod_sel.retain(|id| row_ids.contains(id.as_str()));
        drop(row_ids);
        // Position per selected id, keyed by the rows'
        // borrowed ids so the closures below can mutate the
        // selection (badges catch up next frame).
        let sel_pos: std::collections::HashMap<&str, usize> = {
            let pos_by_id: std::collections::HashMap<&str, usize> = mod_sel
                .iter()
                .enumerate()
                .map(|(pos, id)| (id.as_str(), pos))
                .collect();
            rows.iter()
                .filter_map(|row| pos_by_id.get(row.id).map(|&pos| (row.id, pos)))
                .collect()
        };

        // ── 1. pick mods ────────────────────────────────────────────
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("1 · Pick mods").strong().color(ACCENT));
            if small_hover_button(ui, "All", "Select every loaded mod") {
                mod_sel = rows.iter().map(|r| r.id.to_owned()).collect();
            }
            if small_hover_button(ui, "None", "Clear the selection") {
                mod_sel.clear();
            }
            if small_hover_button(
                ui,
                "A–Z",
                "Order the selection alphabetically by mod name (merge order preset)",
            ) {
                sort_merge_selection(&mut mod_sel, &rows);
            }
            cfg_badge(ui, &format!("{} selected", mod_sel.len()), MUTED);
        });
        muted_small(
            ui,
            "Merge order is the tick order, numbered below — later mods win under \
             whatever and in conflict defaults. Use ↑/↓ to reorder; reordering \
             invalidates the analysis.",
        );
        let mut open_mod: Option<usize> = None;
        let mut reorder: Option<(String, isize)> = None;
        vscroll("merge_mod_rows", 210.0).show(ui, |ui| {
            for row in &rows {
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
                            toggle_merge_selection(&mut mod_sel, row.id, on);
                        }
                        if let Some(pos) = pos {
                            let last = mod_sel.len() - 1;
                            if ui
                                .add_enabled(pos > 0, egui::Button::new("↑").small())
                                .on_hover_text("Earlier in merge order")
                                .clicked()
                            {
                                reorder = Some((row.id.to_owned(), -1));
                            }
                            if ui
                                .add_enabled(pos < last, egui::Button::new("↓").small())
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
                        if small_hover_button(ui, "Edit", "Open this mod in the editor") {
                            open_mod = Some(row.index);
                        }
                    });
                });
                ui.add_space(2.0);
            }
        });
        if let Some((id, delta)) = reorder {
            // A real move changes selected_mod_ids, so the
            // stale-plan check below resets the analysis.
            move_merge_selection(&mut mod_sel, &id, delta);
        }
        // Overlap inputs from the borrowed rows, owned so the
        // rows borrow ends before the `self` calls below.
        // Only when a Conflict Checker report exists; the
        // selected (title, folder) pairs are built only on a
        // cache miss, the per-frame path is just the hash.
        // `sel_pos` lags a tick by one frame in the hash; the
        // selection compare still forces a recount then, and
        // the hash settles next frame.
        let overlap_inputs: OverlapInputs =
            self.conflict_report.as_ref().map(|_| {
                use std::hash::{Hash as _, Hasher as _};
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                for row in &rows {
                    if sel_pos.contains_key(row.id) {
                        row.id.hash(&mut hasher);
                        row.title.hash(&mut hasher);
                        row.folder.hash(&mut hasher);
                    }
                }
                let titles_hash = hasher.finish();
                let cache_hit = self.merge.overlap_cache.as_ref().is_some_and(
                    |(report_gen, sel, hash, _, _)| {
                        *report_gen == self.conflict_report_gen
                            && *sel == mod_sel
                            && *hash == titles_hash
                    },
                );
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
            });
        drop(rows);
        self.merge.mod_sel = mod_sel;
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
        ui.horizontal_wrapped(|ui| {
            ui.label("Loose-file collisions:");
            for (strategy, hint) in [
                (LooseStrategy::Manual, "Pick the winner per file (default, nothing silent)"),
                (LooseStrategy::Whatever, "Last mod in merge order wins, others overwritten"),
                (LooseStrategy::KeepAll, "Keep every version renamed name__<modid>.ext (licences/docs; renamed game files won't load under the original path)"),
                (LooseStrategy::SumBy, "Combine text files into one with a section per mod (documentation; binary falls back to keep-all)"),
            ] {
                if ui
                    .radio(self.merge.loose_strategy == strategy, strategy.label())
                    .on_hover_text(hint)
                    .clicked()
                    && self.merge.loose_strategy != strategy
                {
                    self.merge.loose_strategy = strategy;
                    self.merge_mods_reset_plan();
                }
            }
        });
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
                muted_small(ui, "select at least two mods");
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
        // Overlap data from the last Conflict Checker scan, if any.
        // Cached by (report generation, selection, titles):
        // recounting scanned every report group against every
        // selected label per frame.
        if let Some((titles_hash, selected_owned)) = &overlap_inputs {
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
        let unresolved = match self.merge.plan_cache.as_mut() {
            Some(cache) => match cache.unresolved {
                Some((cached_gen, count)) if cached_gen == self.merge.choices_gen => count,
                _ => {
                    let count = plan
                        .conflicts
                        .iter()
                        .filter(|c| !self.merge.mod_choices.contains_key(&c.key))
                        .count();
                    cache.unresolved = Some((self.merge.choices_gen, count));
                    count
                }
            },
            None => plan
                .conflicts
                .iter()
                .filter(|c| !self.merge.mod_choices.contains_key(&c.key))
                .count(),
        };
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            cfg_badge(ui, &format!("{} items", st.items), MUTED);
            cfg_badge(ui, &format!("{} config", st.config), MUTED);
            cfg_badge(ui, &format!("{} text", st.localization), MUTED);
            cfg_badge(ui, &format!("{} icons", st.icons), MUTED);
            cfg_badge(ui, &format!("{} files", st.files), MUTED);
            if st.textures > 0 {
                cfg_badge(ui, &format!("{} textures", st.textures), MUTED);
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
        if !plan.warnings.is_empty() {
            ui.add_space(4.0);
            egui::CollapsingHeader::new(
                egui::RichText::new(format!("⚠ {} warning(s)", plan.warnings.len())).color(WARNING),
            )
            .id_salt("merge_mods_warnings")
            .show(ui, |ui| {
                for w in &plan.warnings {
                    muted_small(ui, format!("• {w}"));
                }
                if ui.small_button("Open Conflict Checker").clicked() {
                    self.navigate(Page::Conflicts);
                }
            });
        }

        // ── 3. conflicts (git-diff style hunks) ─────────────────────
        if !plan.conflicts.is_empty() || !plan.adb_diffs.is_empty() {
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
                            .any(|c| c.kind == ConflictKind::DuplicateId)
                    },
                    |cache| cache.has_duplicate_id,
                ) && small_hover_button(
                    ui,
                    "Keep both (all duplicate ids)",
                    "Keep every path's version; both load in game",
                ) {
                    for c in &plan.conflicts {
                        if c.kind == ConflictKind::DuplicateId {
                            self.set_mod_choice(c.key.clone(), Choice::KeepBoth);
                        }
                    }
                }
                if small_hover_button(ui, "Reset", "Forget all picks") {
                    self.clear_mod_choices();
                    self.merge.mod_custom.clear();
                }
            });
            // .adb entries get the side-by-side 3-way view
            // (one column per mod, tokens coloured vs
            // vanilla); the rest keep diff hunks.
            for (diff_index, diff) in plan.adb_diffs.iter().enumerate() {
                self.merge_adb_diff_ui(ui, diff_index, diff, labels);
                ui.add_space(6.0);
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
                    .filter(|c| c.kind != ConflictKind::Adb)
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
                            .filter(|(bits, _)| *bits == width.to_bits())
                            .map(|(_, offsets)| std::sync::Arc::clone(offsets))
                    });
                    if let Some(offsets) = cached {
                        offsets
                    } else {
                        let mut offsets = Vec::with_capacity(other.len() + 1);
                        offsets.push(0.0f32);
                        for c in &other {
                            let h = conflict_hunk_height(c, labels, width) + 4.0;
                            offsets.push(offsets.last().copied().unwrap_or(0.0) + h);
                        }
                        let offsets = std::sync::Arc::new(offsets);
                        if let Some(cache) = &mut self.merge.plan_cache {
                            cache.hunk_offsets =
                                Some((width.to_bits(), std::sync::Arc::clone(&offsets)));
                        }
                        offsets
                    }
                };
                let total = offsets.last().copied().unwrap_or(0.0);
                let top = ui.cursor().top();
                let clip = ui.clip_rect();
                let (first, last) =
                    visible_range(&offsets, clip.min.y - top - 400.0, clip.max.y - top + 400.0);
                if first > 0 {
                    ui.allocate_space(egui::vec2(width, offsets[first]));
                }
                ui.skip_ahead_auto_ids(first);
                for c in &other[first..last] {
                    self.merge_conflict_hunk(ui, c, labels);
                    ui.add_space(4.0);
                }
                if last < other.len() {
                    ui.allocate_space(egui::vec2(width, total - offsets[last]));
                }
            }
        }

        // ── 4. merge ────────────────────────────────────────────────
        ui.add_space(8.0);
        ui.label(egui::RichText::new("4 · Merge").strong().color(ACCENT));
        if self.merge.mod_name.trim().is_empty() {
            self.merge.mod_name = "Merged Mod".into();
        }
        if self.merge.mod_id.trim().is_empty() {
            self.merge.mod_id = generate_mod_id("merged_mod", 8);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Name:");
            ui.add(egui::TextEdit::singleline(&mut self.merge.mod_name).desired_width(200.0));
            ui.label("Id:");
            ui.add(egui::TextEdit::singleline(&mut self.merge.mod_id).desired_width(200.0));
            if small_hover_button(ui, "↻", "New random id") {
                let base = self.merge.mod_name.clone();
                self.merge.mod_id = generate_mod_id(&base, 8);
            }
        });
        let id = self.merge.mod_id.trim().to_owned();
        let problem: Option<String> = if !modforge_core::mods::mod_id_valid(&id) {
            Some("Id must be lowercase letters and underscores, starting with a letter.".into())
        } else if self.forge().mods.iter().any(|m| m.id == id) {
            Some("A loaded mod already uses this id.".into())
        } else if self
            .forge
            .as_ref()
            .map(|f| f.user_config.game_dir.clone())
            .filter(|g| !g.trim().is_empty())
            .is_some_and(|g| modforge_core::paths::mod_folder(&g, &id).exists())
        {
            Some("A mod folder with this id already exists.".into())
        } else if self.merge.mod_name.trim().is_empty() {
            Some("Give the merged mod a name.".into())
        } else if unresolved > 0 {
            Some(format!("{unresolved} conflict(s) still need a pick."))
        } else {
            None
        };
        let mut merged = false;
        ui.horizontal(|ui| {
            let can = problem.is_none() && self.busy.is_none();
            if ui
                .add_enabled_ui(can, |ui| primary_button(ui, "Merge into new mod"))
                .inner
                .clicked()
            {
                merged = self.merge_mods_run();
            }
            if !merged {
                if let Some(p) = &problem {
                    muted_small(ui, p.clone());
                } else {
                    muted_small(ui, "Creates the mod and exports it right away.");
                }
            }
        });
        merged
    }

    /// Side-by-side 3-way view for one smart-merged `.adb`:
    /// one column per mod (tokens coloured against vanilla,
    /// no vanilla column), per differing
    /// fragment/attribute entry. Auto-merged entries (only
    /// one distinct change vs vanilla) are counted and can be
    /// listed/overridden; conflicts need a Keep pick.
    fn merge_adb_diff_ui(
        &mut self,
        ui: &mut egui::Ui,
        diff_index: usize,
        diff: &mm::AdbFileDiff,
        labels: &[String],
    ) {
        filled_frame(TITLEBAR, 8.0, (10, 8)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                cfg_badge(ui, "Animation DB", ACCENT);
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
            });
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
            let mut offsets = Vec::with_capacity(heights.len() + 1);
            offsets.push(0.0f32);
            for h in &heights {
                offsets.push(offsets.last().copied().unwrap_or(0.0) + h);
            }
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
                    let top = ui.cursor().top();
                    let clip = ui.clip_rect();
                    let (first, last) =
                        visible_range(&offsets, clip.min.y - top - 400.0, clip.max.y - top + 400.0);
                    if first > 0 {
                        ui.allocate_space(egui::vec2(total_width, offsets[first]));
                    }
                    // Stable widget ids per entry as the
                    // rendered window slides (like show_rows).
                    ui.skip_ahead_auto_ids(first);
                    for row in first..last {
                        // Natural height: wrapped tokens are
                        // never clipped to the estimate.
                        let entry = &diff.entries[shown[row]];
                        self.merge_adb_entry_row(ui, entry, diff.vanilla_found, labels, &columns);
                    }
                    if last < shown.len() {
                        ui.allocate_space(egui::vec2(total_width, total_height - offsets[last]));
                    }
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
                    cfg_badge(ui, side.change.label(), color);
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

    fn merge_conflict_hunk(&mut self, ui: &mut egui::Ui, c: &mm::Conflict, labels: &[String]) {
        let current = self.merge.mod_choices.get(&c.key).cloned();
        filled_frame(TITLEBAR, 8.0, (10, 8)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                cfg_badge(
                    ui,
                    c.kind.label(),
                    if matches!(c.kind, ConflictKind::Config) {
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
                if current.is_some() {
                    cfg_badge(ui, "resolved", SUCCESS);
                } else {
                    cfg_badge(ui, "pick one", CFG_RED);
                }
            });
            if c.kind == ConflictKind::DuplicateId {
                let selected = current == Some(Choice::KeepBoth);
                if ui
                    .radio(selected, "Keep both paths (both load in game)")
                    .clicked()
                {
                    self.set_mod_choice(c.key.clone(), Choice::KeepBoth);
                }
                muted_small(ui, "…or keep only one mod's version:");
            }
            if c.kind == ConflictKind::File {
                ui.horizontal_wrapped(|ui| {
                    muted_small(ui, "…or automated for this file:");
                    for strategy in [
                        LooseStrategy::Whatever,
                        LooseStrategy::KeepAll,
                        LooseStrategy::SumBy,
                    ] {
                        if ui
                            .radio(current == Some(Choice::Loose(strategy)), strategy.label())
                            .clicked()
                        {
                            self.set_mod_choice(c.key.clone(), Choice::Loose(strategy));
                        }
                    }
                });
            }
            for cand in &c.candidates {
                let selected = current == Some(Choice::Mod(cand.mod_index));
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
                        if ui.radio(selected, "Keep").clicked() {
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
            if c.editable {
                let is_custom = matches!(current, Some(Choice::Custom(_)));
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
        });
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
                if ui.small_button("✕").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.merge.sources.remove(i);
            self.merge.plan = None;
            self.merge.choices.clear();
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
            self.spawn_job("ui_loading", move |tx| {
                let result = modforge_core::pak::plan_merge(&sources).map(Box::new);
                let _ = tx.send(JobMsg::MergePlanDone(result));
            });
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
                    let cached = self.merge.pak_offsets.as_ref().and_then(|(bits, offsets)| {
                        (*bits == width.to_bits()).then(|| std::sync::Arc::clone(offsets))
                    });
                    if let Some(offsets) = cached {
                        offsets
                    } else {
                        let mut offsets = Vec::with_capacity(conflicts.len() + 1);
                        offsets.push(0.0f32);
                        for key in conflicts {
                            let display = plan.display_names.get(key).unwrap_or(key);
                            let h = pak_conflict_height(display, plan.entries[key].len(), width);
                            offsets.push(offsets.last().copied().unwrap_or(0.0) + h);
                        }
                        let offsets = std::sync::Arc::new(offsets);
                        self.merge.pak_offsets =
                            Some((width.to_bits(), std::sync::Arc::clone(&offsets)));
                        offsets
                    }
                };
                let total = offsets.last().copied().unwrap_or(0.0);
                let top = ui.cursor().top();
                let clip = ui.clip_rect();
                let (first, last) =
                    visible_range(&offsets, clip.min.y - top - 400.0, clip.max.y - top + 400.0);
                if first > 0 {
                    ui.allocate_space(egui::vec2(width, offsets[first]));
                }
                ui.skip_ahead_auto_ids(first);
                for key in &conflicts[first..last] {
                    let display = plan.display_names.get(key).unwrap_or(key);
                    ui.monospace(display.as_str());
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
                            let selected =
                                self.merge.choices.get(key.as_str()) == Some(&candidate.source);
                            if ui
                                .selectable_label(
                                    selected,
                                    format!("{} ({} bytes)", source_name, candidate.size),
                                )
                                .clicked()
                            {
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
                }
                if last < conflicts.len() {
                    ui.allocate_space(egui::vec2(width, total - offsets[last]));
                }
            }
        }
        let unresolved = match self.merge.pak_unresolved {
            Some((cached_gen, count)) if cached_gen == self.merge.pak_choices_gen => count,
            _ => {
                let count = conflicts
                    .iter()
                    .filter(|k| !self.merge.choices.contains_key(k.as_str()))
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
            // busy was checked above, so spawn cannot refuse.
            self.spawn_job("ui_loading", move |tx| {
                let result = modforge_core::pak::execute_merge(&plan, &choices, &dest);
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
mod tests {
    use super::*;
    use modforge_core::mod_merge::{AdbEntryDiff, AdbFileDiff, AdbSide, ConflictKey};

    fn entry(sides: Vec<(usize, AdbChange, &str)>) -> AdbEntryDiff {
        AdbEntryDiff {
            key: ConflictKey::Adb("test".into()),
            title: "fragment".into(),
            status: AdbEntryStatus::Conflict,
            vanilla: Some("guid=abc · speed=1".into()),
            sides: sides
                .into_iter()
                .map(|(mod_index, change, summary)| AdbSide {
                    mod_index,
                    summary: summary.into(),
                    change,
                })
                .collect(),
        }
    }

    fn diff(entries: Vec<AdbEntryDiff>) -> AdbFileDiff {
        AdbFileDiff {
            dest: "Animations/Mannequin/ADB/test.adb".into(),
            vanilla_found: true,
            entries,
            deletions: Vec::new(),
            agreed: 0,
            identical_to_vanilla: false,
        }
    }

    #[test]
    fn adb_columns_skip_absent_and_narrow_unchanged() {
        // Mod 0 changed, mod 1 identical to vanilla, mod 2
        // does not ship the file at all.
        let d = diff(vec![entry(vec![
            (0, AdbChange::Changed, "guid=abc · speed=2"),
            (1, AdbChange::Unchanged, "guid=abc · speed=1"),
        ])]);
        let columns = adb_columns(&d, 3);
        assert_eq!(
            columns.len(),
            2,
            "2 present mods, absent skipped, no vanilla column"
        );
        assert_eq!(columns[0].mod_index, 0);
        assert_eq!(columns[0].width, ADB_COL_W);
        assert_eq!(columns[1].mod_index, 1);
        assert_eq!(columns[1].width, ADB_COL_NARROW_W);
    }

    #[test]
    fn adb_entry_height_grows_with_summary() {
        let short = entry(vec![(0, AdbChange::Changed, "speed=2")]);
        let long_summary = "token=value \u{b7} ".repeat(40);
        let long = entry(vec![(0, AdbChange::Changed, &long_summary)]);
        let columns = adb_columns(&diff(vec![short.clone()]), 1);
        let labels = vec!["mod_a".to_owned()];
        // Fake exact galley: 19px per wrapped token line.
        let mut token_height = |_vanilla: Option<&str>, side: &AdbSide, width: f32| {
            adb_wrapped_lines(&side.summary, width - 20.0, 7.9) as f32 * 19.0
        };
        let short_h = adb_entry_height(&short, &columns, &labels, &mut token_height);
        let long_h = adb_entry_height(&long, &columns, &labels, &mut token_height);
        assert!(long_h > short_h + 100.0, "long {long_h} vs short {short_h}");
        assert!(short_h >= 118.0);
        // Removed side still gets token height (deleted
        // vanilla tokens render in red).
        let removed = entry(vec![(0, AdbChange::Removed, "(absent)")]);
        assert!(adb_entry_height(&removed, &columns, &labels, &mut token_height) >= 118.0);
        // Absent side (column exists, no side) still gets
        // height for its explicit absence note.
        let absent = entry(vec![]);
        assert!(adb_entry_height(&absent, &columns, &labels, &mut token_height) >= 118.0);
    }

    #[test]
    fn visible_range_flattened() {
        // 10 rows of 100px.
        let offsets: Vec<f32> = (0..=10).map(|i| i as f32 * 100.0).collect();
        assert_eq!(visible_range(&offsets, 0.0, 250.0), (0, 3));
        assert_eq!(visible_range(&offsets, 250.0, 550.0), (2, 6));
        // Scrolled past the end / before the start.
        assert_eq!(visible_range(&offsets, 2000.0, 2400.0), (10, 10));
        assert_eq!(visible_range(&offsets, -800.0, -100.0), (0, 0));
        // Empty list.
        assert_eq!(visible_range(&[0.0], 0.0, 100.0), (0, 0));
    }

    #[test]
    fn conflict_hunk_height_grows_with_candidates() {
        use modforge_core::mod_merge::{Candidate, Conflict};
        let mk = |n: usize, value: &str| Conflict {
            key: ConflictKey::File("Data/x.lua".into()),
            kind: ConflictKind::File,
            title: "Data/x.lua".into(),
            context: "loose file".into(),
            candidates: (0..n)
                .map(|mod_index| Candidate {
                    mod_index,
                    value: value.into(),
                })
                .collect(),
            editable: false,
        };
        let labels = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        let one = conflict_hunk_height(&mk(1, "1 KB"), &labels, 900.0);
        let three = conflict_hunk_height(&mk(3, "1 KB"), &labels, 900.0);
        assert!(three > one + 40.0, "{three} vs {one}");
        let long = conflict_hunk_height(&mk(1, &"x".repeat(600)), &labels, 900.0);
        assert!(long > one + 40.0, "{long} vs {one}");
        assert!(
            pak_conflict_height("a/b.dds", 3, 900.0)
                > pak_conflict_height("a/b.dds", 1, 300.0) - 30.0
        );
    }

    #[test]
    fn adb_diff_segments_colours_vs_vanilla() {
        // nukuhack's example shape: Faster Trough changed a
        // blend duration and added a proc; Keep Your Head
        // deleted the trailing proc.
        let vanilla = "Tags= \u{b7} blend ExitTime=0 Duration=0.3 \u{b7} proc:CameraBoneAnimated";
        let kinds = |summary: &str, change: AdbChange| -> Vec<(String, AdbTokenKind)> {
            adb_diff_segments(Some(vanilla), summary, change)
                .into_iter()
                .flatten()
                .collect()
        };
        let faster = kinds(
            "Tags= \u{b7} blend ExitTime=0 Duration=0 \u{b7} proc:PositionAdjustAlignBone(UseZAxis=false) \u{b7} proc:CameraBoneAnimated",
            AdbChange::Changed,
        );
        assert!(faster.contains(&("Tags=".into(), AdbTokenKind::Same)));
        // Changed value: grey prefix, blue old\u{2192}new.
        assert!(
            faster.contains(&("blend ExitTime=0 Duration=".into(), AdbTokenKind::Same)),
            "{faster:?}"
        );
        assert!(faster.contains(&("0.3\u{2192}0".into(), AdbTokenKind::Changed)));
        assert!(faster.contains(&(
            "proc:PositionAdjustAlignBone(UseZAxis=false)".into(),
            AdbTokenKind::Added
        )));
        assert!(!faster.iter().any(|(_, k)| *k == AdbTokenKind::Deleted));
        // Deletion: deleted vanilla token shown, red, in place.
        let keep = kinds(
            "Tags= \u{b7} blend ExitTime=0 Duration=0.3",
            AdbChange::Changed,
        );
        assert_eq!(
            keep.last(),
            Some(&("proc:CameraBoneAnimated".into(), AdbTokenKind::Deleted))
        );
        // Removed attribute side: vanilla value in red.
        let removed = adb_diff_segments(Some("0.2"), "(absent)", AdbChange::Removed);
        assert_eq!(removed, vec![vec![("0.2".into(), AdbTokenKind::Deleted)]]);
        // Added entry: everything green. No vanilla: grey.
        let added = adb_diff_segments(None, "a=1 \u{b7} b=2", AdbChange::Added);
        assert!(added
            .iter()
            .flatten()
            .all(|(_, k)| *k == AdbTokenKind::Added));
        let unknown = adb_diff_segments(None, "a=1", AdbChange::Unknown);
        assert!(unknown
            .iter()
            .flatten()
            .all(|(_, k)| *k == AdbTokenKind::Same));
    }

    #[test]
    fn adb_wrap_breaks_only_long_words() {
        assert_eq!(adb_wrap_breaks("blend Duration=0.3"), "blend Duration=0.3");
        let guid = "guid:157e1385-b7d2-c099-8ec5-84d27746b924";
        let broken = adb_wrap_breaks(guid);
        assert_eq!(broken.matches('\u{200b}').count(), 1, "{broken}");
        assert_eq!(broken.replace('\u{200b}', ""), guid);
        // Proc params break after '(' / ',', never mid-word.
        let proc = "proc:MovementControlMethod(Horizontal=2, Vertical=0, XyMove=0)";
        let broken = adb_wrap_breaks(proc);
        assert_eq!(broken.replace('\u{200b}', ""), proc);
        for (i, _) in broken.match_indices('\u{200b}') {
            assert!(matches!(broken[..i].chars().last(), Some('(' | ',')));
        }
    }

    #[test]
    fn merge_selection_order_is_explicit() {
        let mut sel: Vec<String> = Vec::new();
        toggle_merge_selection(&mut sel, "b", true);
        toggle_merge_selection(&mut sel, "a", true);
        toggle_merge_selection(&mut sel, "c", true);
        toggle_merge_selection(&mut sel, "a", true); // no dupe
        assert_eq!(sel, ["b", "a", "c"], "tick order is merge order");
        assert!(move_merge_selection(&mut sel, "c", -1));
        assert_eq!(sel, ["b", "c", "a"]);
        assert!(!move_merge_selection(&mut sel, "b", -1), "already first");
        assert!(!move_merge_selection(&mut sel, "a", 1), "already last");
        assert!(!move_merge_selection(&mut sel, "gone", 1));
        toggle_merge_selection(&mut sel, "c", false);
        assert_eq!(sel, ["b", "a"], "untick keeps the rest in order");

        let row = |id: &'static str, title: &'static str| ModRow {
            index: 0,
            id,
            title,
            folder: id,
            items: 0,
            config: 0,
            text: 0,
            icons: 0,
        };
        let rows = vec![row("b", "Beta"), row("a", "alpha")];
        sort_merge_selection(&mut sel, &rows);
        assert_eq!(sel, ["a", "b"], "A-Z by title, case-insensitive");
    }

    #[test]
    fn conflict_label_matching_is_exact() {
        let selected = [("Combat", "combat_mod"), ("Same Name", "same_a")];
        assert!(conflict_label_is_selected("[Local] Combat", &selected));
        assert!(conflict_label_is_selected("[Workshop] Combat", &selected));
        // Suffix titles are different mods (ends_with bug).
        assert!(!conflict_label_is_selected(
            "[Local] Fast Combat",
            &selected
        ));
        // Duplicate titles carry the folder; only ours counts.
        assert!(conflict_label_is_selected(
            "[Local] Same Name {same_a}",
            &selected
        ));
        assert!(!conflict_label_is_selected(
            "[Local] Same Name {same_b}",
            &selected
        ));
        // Manifest-less mod labelled by folder, titled by id.
        assert!(conflict_label_is_selected(
            "[Local] combat_mod",
            &[("combat_id", "combat_mod")]
        ));
        assert!(!conflict_label_is_selected("[Local] Other", &selected));
    }
}
