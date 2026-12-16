//! Page UIs: Home, Mods, Mod Edit, Items, Localization, Archive,
//! Image Convert, KCD Converter, Loadouts, Conflicts, Settings.

use crate::app::{
    open_in_file_manager, App, BundleIds, ConfirmAction, JobMsg, LangTypeFilter, Modal, Page,
    ACCENT, DANGER, MUTED, SUCCESS, SURFACE, TEXT, TITLEBAR, WARNING,
};
use modforge_core::cfg;
use modforge_core::language::Language;
use modforge_core::model::{ItemEntry, ModData, ModItem, LANG_ATTR_HINTS};
use modforge_core::mods::{
    author_name_problem, bump_version, game_dir_problems, generate_mod_id, invalid_mod_ids,
    is_user_mod, mod_id_valid, pak_fingerprint, starting_inventory_read, starting_inventory_write,
    trash_list, trash_move, trash_restore, write_mod_order, LoadoutSlot,
};
use modforge_core::paths::{mod_folder, mods_dir};
use modforge_core::services::{
    check_mod_items, export_mod, icon_rgba_by_id, load_mod, write_manifest,
};
use std::path::PathBuf;

#[derive(Default, Clone, PartialEq, Eq)]
pub struct ModForm {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub created_on: String,
    pub description: String,
    pub modifies_level: bool,
    pub supported: Vec<String>,
}

impl ModForm {
    pub(crate) fn from_mod(m: &ModData) -> Self {
        ModForm {
            id: m.id.clone(),
            name: m.name.clone(),
            author: m.author.clone(),
            version: m.mod_version.clone(),
            created_on: m.created_on.clone(),
            description: m.description.clone(),
            modifies_level: m.modifies_level,
            supported: m.supports_game_versions.clone(),
        }
    }
    fn apply(&self, m: &mut ModData) {
        m.id.clone_from(&self.id);
        m.name.clone_from(&self.name);
        m.author.clone_from(&self.author);
        m.mod_version.clone_from(&self.version);
        m.created_on.clone_from(&self.created_on);
        m.description.clone_from(&self.description);
        m.modifies_level = self.modifies_level;
        m.supports_game_versions = self
            .supported
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
    }
}

#[derive(Default)]
pub struct AudioState {
    pub files: Vec<PathBuf>,
    /// Filtered row indices, keyed by search text; cleared when
    /// the file list is replaced.
    pub filter_cache: Option<(String, Vec<usize>)>,
    pub dir: Option<PathBuf>,
    pub search: String,
    pub playing: Option<PathBuf>,
    pub stream: Option<rodio::OutputStream>,
    pub sink: Option<rodio::Sink>,
}

#[derive(Default)]
pub struct SkinState {
    pub input: String,
    pub output: String,
    pub groups: [bool; 8],
    pub current: Option<String>,
}

#[derive(Default)]
pub struct MergeState {
    pub sources: Vec<PathBuf>,
    pub plan: Option<modforge_core::pak::MergePlan>,
    /// Identical-duplicate count from the plan, computed once on
    /// Analyze instead of scanning per frame.
    pub identical: usize,
    pub choices: std::collections::HashMap<String, usize>,
    pub output: String,
}

/// Scripts page source: not yet picked (first visit inherits the
/// mod being edited), the base game, or a mod. Was
/// `source_chosen: bool` + `mod_index: Option<usize>`, where
/// (false, Some(_)) was meaningless.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum ScriptsSource {
    #[default]
    Unchosen,
    BaseGame,
    Mod(usize),
}

impl ScriptsSource {
    pub const fn mod_index(self) -> Option<usize> {
        match self {
            ScriptsSource::Mod(index) => Some(index),
            ScriptsSource::Unchosen | ScriptsSource::BaseGame => None,
        }
    }
    pub const fn from_mod_index(index: Option<usize>) -> Self {
        match index {
            Some(index) => ScriptsSource::Mod(index),
            None => ScriptsSource::BaseGame,
        }
    }
}

/// Scripts page tab (was `show_entities: bool`).
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum ScriptsTab {
    #[default]
    Scripts,
    Entities,
}

#[derive(Default)]
pub struct ScriptsState {
    pub source: ScriptsSource,
    /// Cached id of the source mod (empty for base game),
    /// refreshed when it no longer matches the forge.
    pub mod_id: String,
    /// LoadScript targets missing from the current source, computed
    /// on reload (reading every script per frame is not an option
    /// at base-game scale).
    pub missing_refs: Vec<String>,
    /// `missing_refs` pre-joined for the warning label (joining
    /// per frame allocated a fresh string every frame).
    pub missing_refs_joined: String,
    /// Index of the entry-point script, computed on reload
    /// (scanning 26k scripts per frame for the warning + star
    /// tag was pure waste).
    pub entry_index: Option<usize>,
    /// Filtered script indices for the virtualized list, keyed by
    /// search text; cleared on reload.
    pub filtered_cache: Option<(String, Vec<usize>)>,
    /// Syntax problems cached by (text hash, text len): the check
    /// ran over the whole editor buffer every frame.
    pub syntax_cache: Option<(u64, usize, Vec<String>)>,
    /// Lowercased script paths, computed on reload for the
    /// entities tab's known-script checks.
    pub known_scripts: std::collections::HashSet<String>,
    pub scripts: Vec<modforge_core::lua::LuaScript>,
    pub selected: Option<usize>,
    pub text: String,
    pub dirty: bool,
    pub search: String,
    /// Autocomplete popup state for the script editor.
    pub completion_selected: usize,
    pub completion_prefix: String,
    /// Editor cursor as a byte offset into `text`, from the last frame.
    pub editor_cursor: Option<usize>,
    pub editor_focused: bool,
    /// (cursor, prefix) the user dismissed with Esc; the popup stays
    /// hidden until either changes.
    pub completion_dismissed: Option<(usize, String)>,
    /// Entities (.ent) tab of the Scripts page.
    pub tab: ScriptsTab,
    pub entities: Vec<modforge_core::entities::EntityDef>,
    /// Entities load lazily on first Entities-tab show (collecting
    /// them on every reload taxed the Scripts tab too); reload
    /// clears this.
    pub entities_loaded: bool,
    pub entity_selected: Option<usize>,
    pub entity_name: String,
    pub entity_script: String,
    pub entity_invisible: bool,
    pub new_entity_name: String,
    pub new_entity_script: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct SettingsForm {
    pub game_dir: String,
    pub user_name: String,
    pub nexus_dir: String,
    pub language: Language,
    pub auto_load: bool,
    pub load_all_icons: bool,
}

impl Default for SettingsForm {
    fn default() -> Self {
        // mirror UserConfig defaults so an untouched form never
        // silently flips a toggle off
        SettingsForm {
            game_dir: String::new(),
            user_name: String::new(),
            nexus_dir: String::new(),
            language: Language::default(),
            auto_load: true,
            load_all_icons: true,
        }
    }
}

impl SettingsForm {
    pub fn from_config(c: &modforge_core::user_config::UserConfig) -> Self {
        SettingsForm {
            game_dir: c.game_dir.clone(),
            user_name: c.user_name.clone(),
            nexus_dir: c.nexus_mods_dir.clone(),
            language: c.language,
            auto_load: c.auto_load_game_data,
            load_all_icons: c.load_all_icons,
        }
    }
}

/// Archive page mode (was a bare `compress: bool`).
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveMode {
    #[default]
    Decompress,
    Compress,
}

#[derive(Default, Clone)]
pub struct ArchiveState {
    pub mode: ArchiveMode,
    pub input: String,
    pub output: String,
    pub done_output: Option<PathBuf>,
}

/// Pre-rendered item-detail rows, computed once per selection.
/// Rebuilding these every frame (serializing every attribute,
/// counting XML descendants, labelling every related item) made
/// scrolling the items list crawl whenever an item was selected.
pub struct ItemDetailCache {
    pub key: crate::app::BundleKey,
    /// (bundle index, class, label, id), excluding the item itself.
    pub related: Vec<(usize, &'static str, String, String)>,
    /// (attribute index, name, shown value, has Copy-XML button,
    /// referenced item id when the value itself is a link).
    pub attrs: Vec<(usize, &'static str, String, bool, Option<String>)>,
    pub storm_xml: Option<String>,
}

/// Cached relation index over the current item pool (source rows
/// first, then base game). Pool entries are (source, row index);
/// the index itself is built once per generation in parallel.
pub struct RelationCache {
    pub generation: u64,
    pub source: Option<usize>,
    pub pool: Vec<(Option<usize>, usize)>,
    pub index: modforge_core::relations::RelationIndex,
}

/// Which layer of the related-items graph a copy operates on
/// (was a bare `direct: bool`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BundleScope {
    Direct,
    Whole,
}

/// Whether a cvar key is in the open cfg file, and how
/// (was `Option<(bool, bool)>` = (present, commented); both can
/// be true at once, so this is a struct, not an enum).
#[derive(Clone, Copy)]
pub struct ConfigPresence {
    pub present: bool,
    pub commented: bool,
}

/// One duplicate-merge decision in the cfg editor: which occurrence
/// survives, where it ends up, and what happens to the others.
#[derive(Clone)]
pub struct ConfigDuplicateDecision {
    pub keep_index: usize,
    pub use_last_position: bool,
    pub comment_others: bool,
    /// Hand-merged surviving line pieces: key spelling, value and
    /// inline comment can each come from a different (even deleted)
    /// occurrence, or be typed manually.
    pub key: String,
    pub value: String,
    pub comment: String,
    /// True once the user explicitly chose (same-value groups are
    /// obvious and count as resolved without a click).
    pub explicit: bool,
}

/// One cvar-catalog row, pre-rendered for the catalog list.
pub struct ConfigCatalogEntry {
    pub key: std::borrow::Cow<'static, str>,
    pub category: std::borrow::Cow<'static, str>,
    pub description: std::borrow::Cow<'static, str>,
    pub kind: &'static str,
    pub is_command: bool,
}

/// Per-frame caches for the config page. The page used to clone
/// the whole document, re-run analysis+summary (twice), rebuild
/// the filtered line list, the duplicate groups and the entire
/// 487-entry catalog with cloned strings on every frame. All of
/// it is keyed by a hash of the document (plus the relevant
/// search/filter text), so an unchanged file costs one hash pass
/// over its strings and no allocations.
#[derive(Default)]
pub struct ConfigCache {
    hash: Option<u64>,
    pub analysis: Vec<cfg::CfgLineAnalysis>,
    pub summary: cfg::CfgSummary,
    pub active_counts: std::collections::BTreeMap<String, usize>,
    pub commented: std::collections::BTreeSet<String>,
    groups: Option<Vec<cfg::CfgDuplicateGroup>>,
    filtered_key: Option<(String, bool, bool)>,
    filtered: Vec<usize>,
    catalog_key: Option<(String, Option<&'static str>, u64)>,
    categories_key: u64,
    categories: Vec<&'static str>,
    entries: Vec<ConfigCatalogEntry>,
}

fn fnv_hash(parts: impl Iterator<Item = impl AsRef<[u8]>>) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for part in parts {
        for &byte in part.as_ref() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn cfg_doc_hash(doc: &cfg::CfgDocument) -> u64 {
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
        edit = edit.id_source(id);
    }
    let edited = ui.add(edit).changed();
    let cleared = !text.is_empty() && small_hover_button(ui, "✕", "Clear search");
    if cleared {
        text.clear();
    }
    edited || cleared
}

pub fn header(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(22.0).strong().color(TEXT));
    ui.add_space(8.0);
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

pub fn combo_value<T: PartialEq + Clone, L: Into<egui::WidgetText>>(
    ui: &mut egui::Ui,
    id_salt: &'static str,
    selected_text: impl Into<egui::WidgetText>,
    value: &mut T,
    options: impl IntoIterator<Item = (T, L)>,
) {
    egui::ComboBox::from_id_salt(id_salt)
        .selected_text(selected_text)
        .show_ui(ui, |ui| {
            for (option, label) in options {
                ui.selectable_value(value, option, label);
            }
        });
}

pub fn language_selector(ui: &mut egui::Ui, id_salt: &'static str, language: &mut Language) {
    combo_value(
        ui,
        id_salt,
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
    vscroll(id_salt, max_height).min_scrolled_height(min_height)
}

pub fn truncate_ellipsis(mut text: String, limit: usize, keep: usize) -> String {
    if text.chars().count() > limit {
        let end = text.char_indices().nth(keep).map_or(text.len(), |(i, _)| i);
        text.truncate(end);
        text.push('…');
    }
    text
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
fn related_section(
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
fn filled_frame(fill: egui::Color32, radius: f32, margin: (i8, i8)) -> egui::Frame {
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

fn cfg_duplicate_badge(ui: &mut egui::Ui, a: &cfg::CfgLineAnalysis) {
    let label = match a.duplicate {
        cfg::DuplicateState::Unique => return,
        cfg::DuplicateState::Effective => "duplicate · effective",
        cfg::DuplicateState::Shadowed => "duplicate · shadowed",
    };
    cfg_badge(ui, label, CFG_RED);
}

fn cfg_badge_if(ui: &mut egui::Ui, count: usize, label: &str, color: egui::Color32) {
    if count > 0 {
        cfg_badge(ui, label, color);
    }
}

fn cfg_text_field(ui: &mut egui::Ui, text: &mut String, width: f32, color: egui::Color32) -> bool {
    ui.add(
        egui::TextEdit::singleline(text)
            .desired_width(width)
            .text_color(color),
    )
    .changed()
}

fn cfg_comment_field(ui: &mut egui::Ui, comment: &mut Option<String>, width: f32) -> bool {
    // Edit in place (cloning the comment per visible row per frame
    // was pure waste); an empty result collapses back to None.
    let was_none = comment.is_none();
    let c = comment.get_or_insert_with(String::new);
    let changed = ui
        .add(
            egui::TextEdit::singleline(c)
                .hint_text("; comment")
                .desired_width(width),
        )
        .changed();
    if (was_none || changed) && comment.as_deref().is_some_and(|c| c.trim().is_empty()) {
        *comment = None;
    }
    changed
}

/// False/true radio pair; returns true when either was clicked.
fn radio_pair(ui: &mut egui::Ui, value: &mut bool, false_label: &str, true_label: &str) -> bool {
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

fn small_hover_button(ui: &mut egui::Ui, label: impl Into<egui::WidgetText>, hover: &str) -> bool {
    ui.small_button(label).on_hover_text(hover).clicked()
}

fn copy_button(ui: &mut egui::Ui, label: &str, text: &str) -> bool {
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
fn dropped_files(ui: &egui::Ui) -> Vec<PathBuf> {
    ui.ctx().input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .collect()
    })
}

fn sized_button(ui: &mut egui::Ui, size: egui::Vec2, label: impl Into<egui::WidgetText>) -> bool {
    ui.add_sized(size, egui::Button::new(label)).clicked()
}

#[derive(Clone, Copy)]
pub enum PathPick<'a> {
    File(&'a str, &'a [&'a str]),
    Save(&'a str, &'a [&'a str]),
    Folder,
}

impl PathPick<'_> {
    fn run(&self) -> Option<PathBuf> {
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
    if ui.button(label).clicked() {
        if let Some(path) = pick.run() {
            *target = path.display().to_string();
            return true;
        }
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
        ui.add(egui::TextEdit::singleline(text).desired_width(width));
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
                if ui.small_button("✕").clicked() {
                    remove = Some(i);
                }
            });
        } else {
            changed |= row(ui, i, item);
            if ui.small_button("✕").clicked() {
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

fn cfg_line_has_issue(line: &cfg::CfgLine, analysis: &cfg::CfgLineAnalysis) -> bool {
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

fn cfg_line_matches(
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
    if let Some(key) = line.setting_key().or(analysis.commented_key.as_deref()) {
        if let Some(info) = cfg::cvar_info(key) {
            let haystack = haystack.to_mut();
            haystack.push(' ');
            haystack.push_str(&info.category);
            haystack.push(' ');
            haystack.push_str(&info.description);
        }
    }
    modforge_core::util::contains_ignore_case(&haystack, search_lower)
}

fn cfg_numeric_step(value: &str) -> f64 {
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

fn cfg_format_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        let mut text = format!("{n:.6}");
        let len = text.trim_end_matches('0').trim_end_matches('.').len();
        text.truncate(len);
        text
    }
}

impl App {
    /// Height for a page's main list: the viewport minus the chrome
    /// above it, with a floor for small windows. Replaces fixed caps
    /// (560px etc.) that made tall windows scroll for no reason.
    pub fn page_list_height(&self, reserved: f32) -> f32 {
        (self.page_height - reserved).max(340.0)
    }

    pub fn page_ui(&mut self, ui: &mut egui::Ui) {
        match self.page {
            Page::Home => self.home_page(ui),
            Page::Mods => self.mods_page(ui),
            Page::ModEdit => self.mod_edit_page(ui),
            Page::Items => self.items_page(ui),
            Page::ItemEdit => self.item_edit_page(ui),
            Page::Storm => self.storm_page(ui),
            Page::Lang => self.lang_page(ui),
            Page::LangEdit => self.lang_edit_page(ui),
            Page::Archive => self.archive_page(ui),
            Page::KcdConverter => self.kcd_page(ui),
            Page::Loadouts => self.loadouts_page(ui),
            Page::Conflicts => self.conflicts_page(ui),
            Page::Audio => self.audio_page(ui),
            Page::Skin => self.skin_page(ui),
            Page::Merge => self.merge_page(ui),
            Page::Scripts => self.scripts_page(ui),
            Page::Config => self.config_page(ui),
            Page::Settings => self.settings_page(ui),
        }
    }

    fn home_page(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(60.0);
            ui.label(
                egui::RichText::new("ModForge")
                    .size(36.0)
                    .strong()
                    .color(ACCENT),
            );
            muted_label(ui, self.t("ui_app_subtitle"));
            ui.add_space(24.0);
            let btn = egui::vec2(320.0, 38.0);
            if primary_button_sized(ui, &self.t("ui_open_mods"), btn).clicked() {
                self.navigate(Page::Mods);
            }
            if primary_button_sized(ui, &self.t("ui_open_items"), btn).clicked() {
                self.navigate(Page::Items);
            }
            if sized_button(ui, btn, self.t("ui_settings")) {
                self.open_settings();
            }
            // recently opened mods (roadmap): indices only, names
            // borrowed at render time instead of cloned per frame
            let mut open = None;
            let mut shown_recent = false;
            for id in &self.recent.ids {
                let Some(i) = self
                    .forge
                    .as_ref()
                    .and_then(|f| f.mods.iter().position(|m| &m.id == id))
                else {
                    continue;
                };
                if !shown_recent {
                    ui.add_space(16.0);
                    muted_label(ui, self.t("ui_recent_mods"));
                    shown_recent = true;
                }
                let m = &self.forge().mods[i];
                let name = if m.name.is_empty() { &m.id } else { &m.name };
                if sized_button(ui, btn, name.as_str()) {
                    open = Some(i);
                }
            }
            if shown_recent {
                if let Some(i) = open {
                    self.open_mod_edit(i);
                    return;
                }
            }
            ui.add_space(12.0);
            if sized_button(ui, btn, "▶ Launch game (Steam)") {
                crate::app::open_in_browser("steam://rungameid/1771300");
            }
            if sized_button(ui, btn, self.t("ui_open_game_dir")) {
                if self.forge().user_config.game_dir.trim().is_empty() {
                    self.warn_key("ui_loadout_no_gamedir", &[]);
                } else {
                    open_in_file_manager(std::path::Path::new(&self.forge().user_config.game_dir));
                }
            }
        });
    }

    // ── Mods ──────────────────────────────────────────────────────────────

    fn mods_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_mods"));
        // drag & drop archives onto the page
        let dropped = dropped_files(ui);
        if !dropped.is_empty() {
            self.install_archives(dropped);
        }
        ui.horizontal(|ui| {
            if primary_button(ui, &self.t("ui_mod_new")).clicked() {
                self.new_mod();
            }
            if ui.button(self.t("ui_refresh")).clicked() {
                {
                    self.rescan_mods();
                    let n = self.forge.as_ref().map_or(0, |f| f.mods.len());
                    self.info_key("ui_mods_loaded_count", &[&n.to_string()]);
                }
            }
            if ui.button(self.t("ui_mod_import")).clicked() {
                self.import_mod();
            }
            if ui.button(self.t("ui_mod_install")).clicked() {
                self.pick_and_install();
            }
            if ui.button(self.t("ui_mod_restore")).clicked() {
                self.restore_pick();
            }
        });
        ui.add_space(8.0);
        let hint = self.t("ui_search_all");
        search_field(ui, &mut self.mod_search, &hint, 280.0, Some("mod_search"));
        ui.add_space(8.0);
        let (unknown, editable_label, external_label, copy_label) = (
            self.t("ui_unknown"),
            self.t("ui_editable"),
            self.t("ui_external"),
            self.t("ui_copy_id"),
        );
        // Indices only: cloning five strings per mod (and lowercasing
        // the search per mod) every frame was pure waste.
        let q = self.mod_search.trim();
        let user = &self.forge().user_config.user_name;
        let mods: Vec<(usize, bool)> = self
            .forge()
            .mods
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                q.is_empty()
                    || modforge_core::util::contains_ignore_case(&m.name, q)
                    || modforge_core::util::contains_ignore_case(&m.id, q)
                    || modforge_core::util::contains_ignore_case(&m.author, q)
            })
            .map(|(idx, m)| {
                let author = if m.author.is_empty() {
                    unknown.as_str()
                } else {
                    m.author.as_str()
                };
                (idx, is_user_mod(author, user))
            })
            .collect();
        let mut open: Option<usize> = None;
        card(ui, "", |ui| {
            if mods.is_empty() {
                muted_label(ui, self.t("ui_mods_not_Found"));
            }
            for &(i, editable) in &mods {
                let m = &self.forge().mods[i];
                let (name, version, id) = (
                    if m.name.is_empty() { &m.id } else { &m.name },
                    &m.mod_version,
                    &m.id,
                );
                let author = if m.author.is_empty() {
                    unknown.as_str()
                } else {
                    m.author.as_str()
                };
                let resp = filled_frame(TITLEBAR, 8.0, (14, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new(name.as_str()).strong().size(16.0));
                                muted_small(ui, format!("v{version} • {author}"));
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let (text, color) = if editable {
                                        (editable_label.as_str(), SUCCESS)
                                    } else {
                                        (external_label.as_str(), WARNING)
                                    };
                                    ui.colored_label(color, text);
                                    if ui.small_button(copy_label.as_str()).clicked() {
                                        ui.ctx().copy_text(id.clone());
                                    }
                                },
                            );
                        });
                    })
                    .response;
                if resp.interact(egui::Sense::click()).double_clicked() {
                    open = Some(i);
                }
                ui.add_space(6.0);
            }
        });
        if let Some(i) = open {
            self.open_mod_edit(i);
        }
    }

    pub(crate) fn new_mod(&mut self) {
        if self.mod_form_dirty() {
            self.confirm_discard(crate::app::PendingDiscard::NewMod);
            return;
        }
        let forge = self.forge_mut();
        let id = generate_mod_id("new_mod", 8);
        let mut m = ModData::new(
            &id,
            "New Mod",
            "Your mod description",
            &forge.user_config.user_name,
            "1.0",
            &modforge_core::util::today(),
        );
        m.supports_game_versions = vec!["1.0".into(), "1.1".into(), "1.2".into()];
        forge.mods.push(m);
        let index = forge.mods.len() - 1;
        self.mark_unexported(index);
        self.open_mod_edit(index);
    }

    fn import_mod(&mut self) {
        let Some(folder) = rfd::FileDialog::new()
            .set_title(self.t("ui_select_mod_folder"))
            .pick_folder()
        else {
            return;
        };
        if let Some(m) = load_mod(&folder) {
            if self.forge().mods.iter().any(|x| x.id == m.id) {
                self.warn_key("ui_mod_already_exists", &[&m.id]);
            } else {
                let msg = self.tf("ui_mod_imported", &[&m.name]);
                let forge = self.forge_mut();
                forge.mods.push(m);
                let idx = forge.mods.len() - 1;
                self.mark_unexported(idx);
                self.success(msg);
            }
        } else {
            self.warn_key("ui_import_failed_mod_null", &[]);
        }
    }

    fn pick_and_install(&mut self) {
        let start = self.forge().user_config.nexus_mods_dir.clone();
        let mut dialog = rfd::FileDialog::new()
            .set_title(self.t("ui_mod_install"))
            .add_filter("Mod archives", &["zip", "7z", "rar", "tar", "gz", "tgz"]);
        if !start.trim().is_empty() {
            dialog = dialog.set_directory(start);
        }
        if let Some(files) = dialog.pick_files() {
            self.install_archives(files);
        }
    }

    fn install_archives(&mut self, files: Vec<PathBuf>) {
        if self.busy.is_some() {
            return;
        }
        let Some(game_dir) = self.game_dir_or_warn() else {
            return;
        };
        self.spawn_job("ui_loading", move |tx| {
            let mods = mods_dir(&game_dir);
            let mut placed = Vec::new();
            let mut errors = Vec::new();
            for file in files {
                match modforge_core::archive::install_archive(&file, &mods) {
                    Ok(names) => {
                        for name in &names {
                            let _ = modforge_core::mods::enable_in_mod_order(&mods, name);
                        }
                        placed.extend(names);
                    }
                    Err(e) => errors.push(e.to_string()),
                }
            }
            let _ = tx.send(JobMsg::Installed(placed, errors));
        });
    }

    fn restore_pick(&mut self) {
        let trash = self.forge().config_dir.join("Trash");
        let entries = trash_list(&trash);
        if entries.is_empty() {
            self.info_key("ui_mod_trash_empty", &[]);
        } else {
            self.modal = Some(Modal::RestoreMod {
                entries,
                selected: 0,
            });
        }
    }

    pub fn restore_mod(&mut self, entry: &std::path::Path) {
        let result = trash_restore(entry, &mods_dir(&self.forge().user_config.game_dir));
        match result {
            Ok(target) => {
                let name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.success_key("ui_mod_restored", &[&name]);
                self.rescan_mods();
            }
            Err(e) => {
                self.error_key("ui_mod_restore_failed", &[&e.to_string()]);
            }
        }
    }

    /// Mod form differs from the stored mod it was opened from.
    pub fn mod_form_dirty(&self) -> bool {
        self.edit_mod
            .and_then(|i| self.forge.as_ref()?.mods.get(i))
            .is_some_and(|m| ModForm::from_mod(m) != self.mod_form)
    }

    /// Settings form differs from the saved config. (Before the
    /// forge loads there is nothing to compare; not dirty.)
    pub fn settings_dirty(&self) -> bool {
        self.forge
            .as_ref()
            .is_some_and(|f| SettingsForm::from_config(&f.user_config) != self.settings)
    }

    /// Open Settings, resetting the form from config — guarded
    /// when that reset would discard unsaved settings edits.
    pub fn open_settings(&mut self) {
        if self.page != Page::Settings && self.settings_dirty() {
            self.confirm_discard(crate::app::PendingDiscard::OpenSettings);
            return;
        }
        self.settings = SettingsForm::from_config(&self.forge().user_config);
        self.navigate(Page::Settings);
    }

    pub fn open_mod_edit(&mut self, index: usize) {
        if self.edit_mod != Some(index) && self.mod_form_dirty() {
            self.confirm_discard(crate::app::PendingDiscard::OpenModEdit(index));
            return;
        }
        if let Some(m) = self.forge.as_ref().and_then(|f| f.mods.get(index)) {
            self.mod_form = ModForm::from_mod(m);
            self.edit_mod = Some(index);
            self.recent.push(&m.id);
            if let Some(forge) = &self.forge {
                let _ = self
                    .recent
                    .save(&forge.config_dir.join("recent-mods.properties"));
            }
            self.navigate(Page::ModEdit);
        }
    }

    fn mod_edit_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_mod_editor"));
        let Some(index) = self.edit_mod else {
            ui.label(self.t("ui_no_item"));
            return;
        };
        if self.forge.as_ref().is_none_or(|f| index >= f.mods.len()) {
            ui.label(self.t("ui_no_item"));
            return;
        }
        let labels = [
            self.t("ui_mod_id"),
            self.t("ui_mod_name"),
            self.t("ui_mod_author"),
            self.t("ui_mod_version"),
            self.t("ui_mod_creation"),
            self.t("ui_mod_description"),
            self.t("ui_mod_modifies_level"),
            self.t("ui_mod_supported_versions"),
            self.t("ui_add_version"),
        ];
        let form = &mut self.mod_form;
        card(ui, "", |ui| {
            egui::Grid::new("mod_form")
                .num_columns(2)
                .spacing([12.0, 10.0])
                .show(ui, |ui| {
                    ui.label(&labels[0]);
                    ui.horizontal(|ui| {
                        ui.text_edit_singleline(&mut form.id);
                        if ui
                            .button("Auto")
                            .on_hover_text("Normalized name from mod name")
                            .clicked()
                        {
                            form.id = modforge_core::mods::slugify(&form.name);
                        }
                    });
                    ui.end_row();
                    form_row(ui, &labels[1], &mut form.name);
                    form_row(ui, &labels[2], &mut form.author);
                    form_row(ui, &labels[3], &mut form.version);
                    form_row(ui, &labels[4], &mut form.created_on);
                    ui.label(&labels[5]);
                    ui.text_edit_multiline(&mut form.description);
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut form.modifies_level, &labels[6]);
                    ui.end_row();
                });
            ui.add_space(8.0);
            section_label(ui, &labels[7]);
            let mut remove: Option<usize> = None;
            for (i, v) in form.supported.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(v);
                    if ui.button("✕").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                form.supported.remove(i);
            }
            if ui.button(&labels[8]).clicked() {
                form.supported.push(String::new());
            }
        });
        ui.horizontal(|ui| {
            if primary_button(ui, &self.t("ui_settings_save")).clicked() {
                self.save_mod(index);
            }
            if primary_button(ui, &self.t("ui_mod_export")).clicked() {
                self.export_clicked(index);
            }
            if danger_button(ui, &self.t("ui_mod_delete")).clicked() {
                let title = self.t("ui_confirm_delete");
                let body = self.tf("ui_delete_mod_confirm", &[&self.mod_form.name]);
                self.confirm(title, body, ConfirmAction::DeleteMod(index));
            }
            if ui
                .button("Import table diff…")
                .on_hover_text(
                    "Diff modified full tables (folder of XML/paks) against the base game; keep changed rows",
                )
                .clicked()
            {
                self.import_table_diff(index);
            }
            if ui.button(self.t("ui_open_folder")).clicked() {
                let forge = self.forge();
                let folder = mod_folder(
                    &forge.user_config.game_dir,
                    forge.mods.get(index).map_or("", |m| &m.id),
                );
                open_in_file_manager(&folder);
            }
            if ui.button(self.t("ui_back")).clicked() {
                self.navigate_back();
            }
        });
    }

    fn validate_mod_form(&mut self) -> bool {
        if self.mod_form.name.trim().is_empty() {
            self.error_key("ui_error_mod_name_required", &[]);
            return false;
        }
        if self.mod_form.version.trim().is_empty() {
            self.error_key("ui_error_mod_version_required", &[]);
            return false;
        }
        if !mod_id_valid(&self.mod_form.id) {
            let msg = self.tf("ui_modid_invalid", &[&self.mod_form.id]);
            self.error(msg);
            return false;
        }
        for v in &self.mod_form.supported {
            let v = v.trim();
            if v.is_empty() {
                continue;
            }
            // game expects ^\d+\.\d+(\.\d+|\*)?$
            let mut parts = v.split('.');
            let numeric = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
            let ok = parts.next().is_some_and(numeric)
                && parts.next().is_some_and(numeric)
                && parts.next().is_none_or(|p| p == "*" || numeric(p))
                && parts.next().is_none();
            if !ok {
                self.error(format!(
                    "Invalid game version: {v} (expected e.g. 1.2 or 1.2.*)"
                ));
                return false;
            }
        }
        true
    }

    fn save_mod(&mut self, index: usize) -> bool {
        if !self.validate_mod_form() {
            return false;
        }
        // renaming onto another mod's id would overwrite it
        if self.forge.as_ref().is_some_and(|f| {
            f.mods
                .iter()
                .enumerate()
                .any(|(i, m)| i != index && m.id == self.mod_form.id)
        }) {
            let msg = self.tf("ui_mod_already_exists", &[&self.mod_form.id]);
            self.error(msg);
            return false;
        }
        {
            let Some(forge) = self.forge.as_mut() else {
                return false;
            };
            let Some(slot) = forge.mods.get_mut(index) else {
                return false;
            };
            self.mod_form.apply(slot);
        };
        if self.forge().user_config.game_dir.trim().is_empty() {
            self.warn_key("ui_loadout_no_gamedir", &[]);
            return false;
        }
        let (ok, msg) = {
            let forge = self.forge();
            let Some(m) = forge.mods.get(index) else {
                return false;
            };
            let ok = write_manifest(&forge.user_config.game_dir, m).is_ok();
            let folder = mod_folder(&forge.user_config.game_dir, &m.id);
            let _ = cfg::save_mod_config(&folder, &m.id, &m.config);
            (ok, ok.then(|| self.tf("ui_manifest_saved", &[&m.name])))
        };
        if let Some(msg) = msg {
            self.success(msg);
        } else {
            self.error_key("ui_manifest_save_failed", &[]);
        }
        ok
    }

    fn export_clicked(&mut self, index: usize) {
        if !mod_id_valid(&self.mod_form.id) {
            let msg = self.tf("ui_modid_invalid", &[&self.mod_form.id]);
            self.error(msg);
            return;
        }
        // apply form first so checks run on what will be exported
        // (Java checked the pre-edit state)
        let findings = {
            let Some(forge) = self.forge.as_mut() else {
                return;
            };
            let Some(slot) = forge.mods.get_mut(index) else {
                return;
            };
            self.mod_form.apply(slot);
            let Some(m) = forge.mods.get(index) else {
                return;
            };
            check_mod_items(m, &forge.user_config.game_dir)
        };
        if findings.is_empty() {
            self.start_export(index);
        } else {
            let errors = findings
                .iter()
                .filter(|f| f.issue.severity == modforge_core::catalog::Severity::Error)
                .count();
            let warnings = findings.len() - errors;
            let mut body = String::new();
            for f in findings.iter().take(40) {
                if !body.is_empty() {
                    body.push('\n');
                }
                let mark = if f.issue.severity == modforge_core::catalog::Severity::Error {
                    "✖"
                } else {
                    "⚠"
                };
                use std::fmt::Write as _;
                let _ = write!(
                    body,
                    "{mark} {} {}",
                    f.item_id.as_deref().unwrap_or(""),
                    f.issue
                );
            }
            self.modal = Some(Modal::ExportCheck {
                mod_index: index,
                body,
                errors,
                warnings,
            });
        }
    }

    pub fn start_export(&mut self, index: usize) {
        if self.busy.is_some() {
            return;
        }
        let forge = self.forge();
        let Some(mut m) = forge.mods.get(index).cloned() else {
            return;
        };
        let config_dir = forge.config_dir.clone();
        let Some(game_dir) = self.game_dir_or_warn() else {
            return;
        };
        // manifest first, like Java
        let _ = write_manifest(&game_dir, &m);
        let _ = cfg::save_mod_config(&mod_folder(&game_dir, &m.id), &m.id, &m.config);
        self.spawn_job("ui_loading", move |tx| {
            // roadmap: automatic version bump when the build changes
            let folder = mod_folder(&game_dir, &m.id);
            let before = pak_fingerprint(&folder);
            let had_paks = before != pak_fingerprint(&folder.join("does-not-exist"));
            let exported = export_mod(&m, &game_dir, &config_dir);
            let after = pak_fingerprint(&folder);
            let bumped = (exported.is_ok() && had_paks && after != before).then(|| {
                m.mod_version = bump_version(&m.mod_version);
                let _ = write_manifest(&game_dir, &m);
                std::mem::take(&mut m.mod_version)
            });
            let outcome = exported
                .map(|done| crate::app::ExportDone {
                    bumped_version: bumped,
                    backup_warning: done.backup_warning,
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(JobMsg::Exported(m.id, outcome));
        });
    }

    pub fn delete_mod(&mut self, index: usize) {
        let Some(id) = self.forge().mods.get(index).map(|m| m.id.clone()) else {
            return;
        };
        let result = {
            let forge = self.forge();
            let folder = mod_folder(&forge.user_config.game_dir, &id);
            folder.exists().then(|| {
                trash_move(
                    &mods_dir(&forge.user_config.game_dir),
                    &folder,
                    &forge.config_dir.join("Trash"),
                )
            })
        };
        if let Some(result) = result {
            match result {
                Ok(target) => {
                    self.success_key("ui_mod_trashed", &[&id, &target.display().to_string()]);
                }
                Err(e) => {
                    self.error_key("ui_delete_failed", &[&e.to_string()]);
                    return;
                }
            }
        }
        let forge = self.forge_mut();
        if index < forge.mods.len() {
            forge.mods.remove(index);
        }
        self.unexported.remove(&id);
        self.edit_mod = None;
        self.navigate(Page::Mods);
    }

    // ── Items ─────────────────────────────────────────────────────────────

    pub fn mod_selector(
        &self,
        ui: &mut egui::Ui,
        id: &str,
        value: &mut Option<usize>,
        include_base: bool,
    ) {
        // Borrow names instead of cloning every mod name per frame.
        let mods: &[ModData] = self.forge.as_ref().map_or(&[], |f| f.mods.as_slice());
        const fn name_of(m: &ModData) -> &str {
            if m.name.is_empty() {
                m.id.as_str()
            } else {
                m.name.as_str()
            }
        }
        let base = self.t("ui_base_game");
        let current = value
            .and_then(|i| mods.get(i))
            .map_or(base.as_str(), name_of);
        egui::ComboBox::from_id_salt(id)
            .selected_text(current)
            .show_ui(ui, |ui| {
                if include_base {
                    ui.selectable_value(value, None, base.as_str());
                }
                if mods.is_empty() {
                    ui.label(self.t("ui_mods_not_Found"));
                }
                for (i, m) in mods.iter().enumerate() {
                    ui.selectable_value(value, Some(i), name_of(m));
                }
            });
    }

    pub fn source_data(&self, source: Option<usize>) -> &ModData {
        let forge = self.forge();
        match source {
            Some(i) => forge.mods.get(i).unwrap_or(&forge.game),
            None => &forge.game,
        }
    }

    pub fn source_items(&self, source: Option<usize>) -> &[ModItem] {
        &self.source_data(source).items
    }

    fn items_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_items"));
        ui.horizontal(|ui| {
            // item history (also mouse side buttons / Alt+arrows)
            let pos = self.item_history_pos;
            let can_back = pos.is_some_and(|p| p > 0);
            let can_forward =
                pos.is_some_and(|p| p + 1 < self.item_history.len());
            if ui
                .add_enabled(can_back, egui::Button::new("◀"))
                .on_hover_text("Previous item (mouse back button / Alt+Left)")
                .clicked()
            {
                self.navigate_item_history(-1);
            }
            if ui
                .add_enabled(can_forward, egui::Button::new("▶"))
                .on_hover_text("Next item (mouse forward button / Alt+Right)")
                .clicked()
            {
                self.navigate_item_history(1);
            }
            if let Some(p) = pos {
                ui.label(
                    egui::RichText::new(format!("{}/{}", p + 1, self.item_history.len()))
                        .color(MUTED)
                        .size(11.0),
                )
                .on_hover_text("Item history — kept across restarts, entries only drop when their mod is deleted");
            }
            ui.separator();
            ui.label(self.t("ui_mod"));
            let mut source = self.item_source;
            self.mod_selector(ui, "items_mod", &mut source, true);
            if source != self.item_source {
                self.item_source = source;
                self.selected_item = None;
            }
            ui.label(self.t("ui_type"));
            egui::ComboBox::from_id_salt("items_type")
                .selected_text(match self.item_type_filter {
                    Some(entry) => std::borrow::Cow::Owned(entry.display_name()),
                    None => std::borrow::Cow::Borrowed("All Types"),
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.item_type_filter, None, "All Types");
                    static ENTRIES: std::sync::OnceLock<Vec<&'static ItemEntry>> =
                        std::sync::OnceLock::new();
                    let entries = ENTRIES.get_or_init(|| {
                        let mut entries: Vec<&'static ItemEntry> = ItemEntry::all()
                            .iter()
                            .filter(|e| e.show_in_display)
                            .collect();
                        entries.sort_by_key(|e| e.display_name());
                        entries.dedup_by_key(|e| e.class);
                        entries
                    });
                    for &entry in entries {
                        ui.selectable_value(
                            &mut self.item_type_filter,
                            Some(entry),
                            entry.display_name(),
                        );
                    }
                });
            let hint = self.t("ui_search_all");
            search_field(ui, &mut self.item_search, &hint, 260.0, Some("item_search"));
        });
        ui.add_space(8.0);
        // Take the cached indices out for the frame: the list and
        // detail closures need &mut self, so a plain &[usize] borrow
        // of the cache cannot span them. Restored below if the key
        // still matches (detail actions may bump the generation).
        self.ensure_filtered_item_indices();
        let Some((filter_key, items)) = self.filter_cache.take() else {
            return;
        };
        ui.horizontal_top(|ui| {
            let list_width = (ui.available_width() * 0.42).max(280.0);
            ui.vertical(|ui| {
                ui.set_width(list_width);
                {
                    if items.is_empty() {
                        muted_label(ui, self.t("ui_no_items_to_display"));
                    }
                    let row_count = items.len();
                    let mut clicked: Option<usize> = None;
                    vscroll_min("items_list", 320.0, self.page_list_height(150.0)).show_rows(
                        ui,
                        24.0,
                        row_count,
                        |ui, range| {
                            for &idx in &items[range] {
                                // Lightweight row data only. Cloning the
                                // whole ModItem (attributes, nested XML)
                                // for every visible row on every frame
                                // was the scroll lag.
                                let (selected, label, icon_id) = {
                                    let item = &self.source_items(self.item_source)[idx];
                                    // Identity compare, not deep
                                    // ModItem equality over every
                                    // attribute of every visible row.
                                    let selected = self.selected_item.as_ref().is_some_and(|s| {
                                        s.entry.class == item.entry.class
                                            && s.id == item.id
                                            && s.path == item.path
                                    });
                                    let text = format!(
                                        "{} · {}",
                                        item.entry.class,
                                        item.display_label_ref()
                                    );
                                    let label = truncate_ellipsis(text, 52, 52);
                                    (selected, label, item.icon_id_ref().map(str::to_owned))
                                };
                                ui.horizontal(|ui| {
                                    let tex = icon_id
                                        .as_deref()
                                        .and_then(|id| self.icon_texture_for_id(ui.ctx(), id));
                                    if let Some(tex) = tex {
                                        ui.image((tex.id(), egui::vec2(20.0, 20.0)));
                                    } else {
                                        ui.add_space(24.0);
                                    }
                                    if ui.selectable_label(selected, label).clicked() {
                                        clicked = Some(idx);
                                    }
                                });
                            }
                        },
                    );
                    if let Some(idx) = clicked {
                        let item = self.source_items(self.item_source)[idx].clone();
                        self.select_item(item);
                    }
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                self.item_detail(ui);
            });
        });
        if self.filter_cache.is_none() && self.filter_key_matches(&filter_key) {
            self.filter_cache = Some((filter_key, items));
        }
    }

    fn filter_key_matches(&self, key: &crate::app::FilterKey) -> bool {
        key.generation == self.items_generation
            && key.source == self.item_source
            && key.search == self.item_search
            && match (key.entry, self.item_type_filter) {
                (Some(a), Some(b)) => std::ptr::eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }

    fn ensure_filtered_item_indices(&mut self) {
        // egui is immediate-mode: this ran a full scan + sort over every
        // base-game row on every frame. Cache keyed by generation (item
        // mutations bump it), source, type filter and search text.
        if self
            .filter_cache
            .as_ref()
            .is_some_and(|(key, _)| self.filter_key_matches(key))
        {
            return;
        }
        let key = crate::app::FilterKey {
            generation: self.items_generation,
            source: self.item_source,
            entry: self.item_type_filter,
            search: self.item_search.clone(),
        };
        let source = self.source_items(self.item_source);
        let needle = self.item_search.trim();
        let mut indices: Vec<usize> = source
            .iter()
            .enumerate()
            .filter(|(_, i)| {
                self.item_type_filter
                    .is_none_or(|entry| std::ptr::eq(entry, i.entry))
                    && (needle.is_empty()
                        || modforge_core::util::contains_ignore_case(&i.id, needle)
                        || modforge_core::util::contains_ignore_case(i.display_label_ref(), needle))
            })
            .map(|(idx, _)| idx)
            .collect();
        indices.sort_by(|&a, &b| source[a].id.cmp(&source[b].id));
        self.filter_cache = Some((key, indices));
    }

    fn ensure_relation_cache(&mut self) {
        let fresh = self.relation_cache.as_ref().is_some_and(|cache| {
            cache.generation == self.items_generation && cache.source == self.item_source
        });
        if fresh {
            return;
        }
        let Some(forge) = &self.forge else { return };
        let mut pool: Vec<(Option<usize>, usize)> = Vec::new();
        let mut refs: Vec<&ModItem> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let sources: Vec<(Option<usize>, &Vec<ModItem>)> = match self.item_source {
            Some(i) => vec![
                (Some(i), &forge.mods.get(i).unwrap_or(&forge.game).items),
                (None, &forge.game.items),
            ],
            None => vec![(None, &forge.game.items)],
        };
        for (source, items) in sources {
            for (idx, item) in items.iter().enumerate() {
                if seen.insert((item.entry.class, item.id.as_str())) {
                    pool.push((source, idx));
                    refs.push(item);
                }
            }
        }
        let index = modforge_core::relations::RelationIndex::build_parallel(&refs);
        self.relation_cache = Some(RelationCache {
            generation: self.items_generation,
            source: self.item_source,
            pool,
            index,
        });
    }

    fn pool_item(&self, pos: usize) -> Option<ModItem> {
        self.pool_item_ref(pos).cloned()
    }

    fn pool_item_ref(&self, pos: usize) -> Option<&ModItem> {
        let cache = self.relation_cache.as_ref()?;
        let (source, idx) = cache.pool.get(pos)?;
        self.forge.as_ref()?;
        self.source_items(*source).get(*idx)
    }

    /// Clone bundle rows out of the pool — only when a copy /
    /// duplicate action actually fires, never per selection.
    /// Empty positions (item not in the pool) mean just itself.
    fn materialize_bundle(&self, positions: &[usize], fallback: &ModItem) -> Vec<ModItem> {
        let items: Vec<ModItem> = positions
            .iter()
            .filter_map(|&pos| self.pool_item(pos))
            .collect();
        if items.is_empty() {
            vec![fallback.clone()]
        } else {
            items
        }
    }

    /// Item whose id is exactly `id`, for clickable attribute values.
    fn item_by_id(&mut self, id: &str) -> Option<ModItem> {
        self.ensure_relation_cache();
        let pos = *self
            .relation_cache
            .as_ref()?
            .index
            .positions_with_id(id)
            .first()?;
        self.pool_item(pos)
    }

    /// Take the (direct or whole) bundle's pool positions out of
    /// its cache for the frame; the caller puts them back. Rows are
    /// cloned only when a copy/duplicate/jump action fires —
    /// deep-cloning up to 50 items on every selection, while
    /// Related sits collapsed, was pure click latency.
    fn take_related_bundle(
        &mut self,
        item: &ModItem,
        scope: BundleScope,
    ) -> (crate::app::BundleKey, Vec<usize>) {
        let cache_slot = if scope == BundleScope::Direct {
            &mut self.direct_bundle_cache
        } else {
            &mut self.bundle_cache
        };
        if cache_slot.as_ref().is_some_and(|(key, _)| {
            key.generation == self.items_generation
                && key.source == self.item_source
                && key.class == item.entry.class
                && key.id == item.id
        }) {
            if let Some(hit) = cache_slot.take() {
                return hit;
            }
        }
        let key = crate::app::BundleKey {
            generation: self.items_generation,
            source: self.item_source,
            class: item.entry.class,
            id: item.id.clone(),
        };
        self.ensure_relation_cache();
        let positions: Vec<usize> = match self.relation_cache.as_ref() {
            Some(cache) => match cache.index.position_of(item.entry.class, &item.id) {
                Some(start) if scope == BundleScope::Direct => cache.index.direct_positions(start),
                Some(start) => cache.index.bundle_positions(start),
                None => Vec::new(),
            },
            None => Vec::new(),
        };
        (key, positions)
    }

    fn item_detail(&mut self, ui: &mut egui::Ui) {
        // Take the selection snapshot out for the frame (detail
        // actions need &mut self); restored below unless a jump
        // replaced it.
        let Some(item) = self.selected_item.take() else {
            ui.strong(self.t("ui_select_item"));
            muted_label(ui, self.t("ui_details_appear_here"));
            return;
        };
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(item.display_label())
                    .strong()
                    .size(16.0),
            );
            ui.label(
                egui::RichText::new(item.entry.class)
                    .color(ACCENT)
                    .size(12.0),
            );
            if let Some(tex) = self.icon_texture(ui.ctx(), &item) {
                ui.image((tex.id(), egui::vec2(48.0, 48.0)));
            }
        });
        muted_small(ui, format!("{} {}", self.t("ui_path"), item.path));
        // Related items (Perk <-> PerkBuff <-> Buff etc.), excluding the
        // item itself — it is already on screen, listing it again under
        // Related was a duplicate. The full bundle (with self) is still
        // what the copy-bundle actions operate on.
        // Pool positions only; rows clone on copy/duplicate/jump.
        // Empty positions = item not in pool = bundle of just itself.
        let (bundle_key, bundle) = self.take_related_bundle(&item, BundleScope::Whole);
        let (direct_key, direct_bundle) = self.take_related_bundle(&item, BundleScope::Direct);
        let bundle_len = bundle.len().max(1);
        let direct_len = direct_bundle.len().max(1);
        // (scope, copy-to-mod target) or (scope, duplicate-here mod)
        let mut pending_bundle_modal: Option<(BundleScope, usize)> = None;
        let mut pending_duplicate: Option<(BundleScope, usize)> = None;
        // Pre-rendered detail rows, rebuilt only when the selection
        // or item data changes — not on every frame while scrolling.
        let detail_fresh = self.detail_cache.as_ref().is_some_and(|cache| {
            cache.key.generation == self.items_generation
                && cache.key.source == self.item_source
                && cache.key.class == item.entry.class
                && cache.key.id == item.id
        });
        if !detail_fresh {
            let detail_key = crate::app::BundleKey {
                generation: self.items_generation,
                source: self.item_source,
                class: item.entry.class,
                id: item.id.clone(),
            };
            self.detail_cache = Some(ItemDetailCache {
                key: detail_key,
                related: bundle
                    .iter()
                    .filter_map(|&pos| self.pool_item_ref(pos).map(|rel| (pos, rel)))
                    .filter(|(_, rel)| !(rel.entry.class == item.entry.class && rel.id == item.id))
                    .map(|(pos, rel)| (pos, rel.entry.class, rel.display_label(), rel.id.clone()))
                    .collect(),
                attrs: {
                    let link_ids: std::collections::HashSet<&str> = item
                        .attributes()
                        .iter()
                        .filter_map(|attr| match &attr.value {
                            modforge_core::model::AttrValue::Str(v)
                            | modforge_core::model::AttrValue::Uuid(v)
                                if v != &item.id
                                    && !item.entry.id_keys().any(|k| k == attr.name) =>
                            {
                                Some(v.as_str())
                            }
                            _ => None,
                        })
                        .filter(|v| {
                            self.relation_cache
                                .as_ref()
                                .is_some_and(|cache| !cache.index.positions_with_id(v).is_empty())
                        })
                        .collect();
                    item.attributes()
                        .iter()
                        .enumerate()
                        .map(|(index, attr)| {
                            let value = attr.display_value();
                            let shown = truncate_ellipsis(value, 300, 300);
                            let copy_xml = matches!(
                                &attr.value,
                                modforge_core::model::AttrValue::XmlNode(node)
                                    if node.descendant_count_capped(3) > 3
                            );
                            let link = match &attr.value {
                                modforge_core::model::AttrValue::Str(v)
                                | modforge_core::model::AttrValue::Uuid(v)
                                    if link_ids.contains(v.as_str()) =>
                                {
                                    Some(v.clone())
                                }
                                _ => None,
                            };
                            (index, attr.name, shown, copy_xml, link)
                        })
                        .collect()
                },
                storm_xml: item.storm().map(|storm| storm.serialize()),
            });
        }
        let Some(detail) = self.detail_cache.take() else {
            // Cache was just built above; if it vanished anyway,
            // restore the selection and render nothing this frame.
            self.selected_item = Some(item);
            return;
        };
        let related = &detail.related;
        let mut jump: Option<ModItem> = None;
        let mut jump_pos: Option<usize> = None;
        let mut jump_id: Option<&str> = None;
        // One scroll area for actions + related + attributes, with its
        // own id so it never shares scroll state with the items list,
        // and auto_shrink off so the scrollbar stays at the right edge
        // instead of jumping with the widest visible row.
        vscroll_min("item_detail", 320.0, self.page_list_height(210.0)).show(ui, |ui| {
            ui.group(|ui| {
                section_label(ui, "Actions");
                ui.horizontal_wrapped(|ui| {
                    if ui.button(self.t("ui_copy_id")).clicked() {
                        ui.ctx().copy_text(item.id.clone());
                        self.success_key("ui_copied_id", &[&item.id]);
                    }
                    if ui.button(self.t("ui_copy_all_details")).clicked() {
                        ui.ctx().copy_text(item.details());
                        self.success_key("ui_copied_all_details", &[]);
                    }
                    if ui.button(self.t("ui_edit_item")).clicked() {
                        self.open_item_editor(item.clone(), self.item_source);
                    }
                    if ui.button(self.t("ui_add_to_mod")).clicked() {
                        self.modal = Some(Modal::AddToMod {
                            item: item.clone(),
                            selected: 0,
                        });
                    }
                    if ui.button(self.t("ui_edit_lang")).clicked() {
                        self.open_lang_editor_item(&item);
                    }
                    if ui.button(self.t("ui_starting_inventory_toggle")).clicked() {
                        self.toggle_starting_inventory(&item);
                    }
                    if self.item_source.is_some()
                        && item.icon_id_ref().is_some()
                        && ui.button(self.t("ui_replace_icon")).clicked()
                    {
                        self.replace_icon(&item);
                    }
                    if let Some(mod_index) = self.item_source {
                        if danger_button(ui, "✕").clicked() {
                            let title = self.t("ui_delete_item_title");
                            let body = self.tf("ui_delete_item_confirm", &[&item.id]);
                            self.confirm(
                                title,
                                body,
                                ConfirmAction::DeleteItem {
                                    mod_index,
                                    item: Box::new(item.clone()),
                                },
                            );
                        }
                    }
                });
            });
            if !related.is_empty() {
                ui.add_space(8.0);
                // Collapsed by default: relations run both ways, so
                // this list is often dozens of rows the user did
                // not ask for. Direct references are clickable in
                // the attribute list below instead.
                related_section(
                    ui,
                    related.len(),
                    ("related", item.entry.class, &item.id),
                    |ui| {
                        for (pos, class, label, id) in related {
                            if related_row(ui, class, label, id) {
                                jump_pos = Some(*pos);
                            }
                        }
                        // Direct is a subset of the whole bundle, so
                        // equal lengths mean identical sets: one
                        // button instead of two doing the same thing.
                        let same = direct_len == bundle_len;
                        ui.horizontal_wrapped(|ui| {
                            let copies: [(String, &str, BundleScope); 2] = if same {
                                [
                                    (
                                        format!("Copy bundle ({}) to mod…", bundle_len),
                                        "",
                                        BundleScope::Whole,
                                    ),
                                    (String::new(), "", BundleScope::Whole),
                                ]
                            } else {
                                [
                                    (
                                        format!("Copy direct ({}) to mod…", direct_len),
                                        "This item plus rows directly connected to it (one layer)",
                                        BundleScope::Direct,
                                    ),
                                    (
                                        format!("Copy whole bundle ({}) to mod…", bundle_len),
                                        "Everything connected, transitively",
                                        BundleScope::Whole,
                                    ),
                                ]
                            };
                            for (label, hover, scope) in
                                copies.iter().take(if same { 1 } else { 2 })
                            {
                                let mut button = ui.button(label);
                                if !hover.is_empty() {
                                    button = button.on_hover_text(*hover);
                                }
                                if button.clicked() {
                                    // Deferred: rows materialize
                                    // into the modal after the scroll
                                    // closure, only on this click.
                                    pending_bundle_modal =
                                        Some((*scope, self.item_source.unwrap_or(0)));
                                }
                            }
                            if let Some(mod_index) = self.item_source {
                                let duplicates: [(&str, BundleScope); 2] = if same {
                                    [
                                        ("Duplicate bundle here (new ids)", BundleScope::Whole),
                                        ("", BundleScope::Whole),
                                    ]
                                } else {
                                    [
                                        ("Duplicate direct here (new ids)", BundleScope::Direct),
                                        (
                                            "Duplicate whole bundle here (new ids)",
                                            BundleScope::Whole,
                                        ),
                                    ]
                                };
                                for (label, scope) in
                                    duplicates.iter().take(if same { 1 } else { 2 })
                                {
                                    if ui.button(*label).clicked() {
                                        pending_duplicate = Some((*scope, mod_index));
                                    }
                                }
                            }
                        });
                    },
                );
            }
            // STORM items have no attribute rows; show the document
            // XML where an ordinary item's data would be.
            if let Some(storm_xml) = &detail.storm_xml {
                ui.add_space(8.0);
                section_label(ui, "XML preview");
                ui.add(
                    egui::Label::new(egui::RichText::new(storm_xml).monospace().size(12.0))
                        .selectable(true),
                );
            }
            ui.add_space(8.0);
            for (index, name, shown, copy_xml, link) in &detail.attrs {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{name}:"))
                            .color(ACCENT)
                            .size(13.0),
                    );
                    if let Some(target_id) = link {
                        // The referenced id itself is the link.
                        if ui
                            .link(egui::RichText::new(shown).size(13.0).monospace())
                            .on_hover_text("Open the referenced item")
                            .clicked()
                        {
                            jump_id = Some(target_id);
                        }
                    } else {
                        ui.add(
                            egui::Label::new(egui::RichText::new(shown).size(13.0))
                                .selectable(true),
                        );
                    }
                    if *copy_xml
                        && small_hover_button(
                            ui,
                            "Copy XML",
                            "Copy the full nested XML tree (the preview is bounded)",
                        )
                    {
                        if let Some(modforge_core::model::AttrValue::XmlNode(node)) =
                            item.attributes().get(*index).map(|attr| &attr.value)
                        {
                            ui.ctx().copy_text(node.render(0));
                        }
                    }
                });
            }
        });
        if let Some(id) = jump_id {
            jump = self.item_by_id(id);
        } else if let Some(pos) = jump_pos {
            jump = self.pool_item(pos);
        }
        self.detail_cache = Some(detail);
        if let Some((scope, selected)) = pending_bundle_modal {
            let positions = if scope == BundleScope::Direct {
                &direct_bundle
            } else {
                &bundle
            };
            let items = self.materialize_bundle(positions, &item);
            self.modal = Some(Modal::AddBundleToMod {
                items,
                selected,
                ids: BundleIds::AssignNew,
            });
        }
        if let Some((scope, mod_index)) = pending_duplicate {
            let positions = if scope == BundleScope::Direct {
                &direct_bundle
            } else {
                &bundle
            };
            let items = self.materialize_bundle(positions, &item);
            self.add_bundle_to_mod(&items, mod_index, BundleIds::AssignNew);
        }
        if self.bundle_cache.is_none() {
            self.bundle_cache = Some((bundle_key, bundle));
        }
        if self.direct_bundle_cache.is_none() {
            self.direct_bundle_cache = Some((direct_key, direct_bundle));
        }
        if let Some(target) = jump {
            self.select_item(target);
        } else if self.selected_item.is_none() {
            self.selected_item = Some(item);
        }
    }

    fn icon_texture(&mut self, ctx: &egui::Context, item: &ModItem) -> Option<egui::TextureHandle> {
        self.icon_texture_for_id(ctx, item.icon_id_ref()?)
    }

    fn icon_texture_for_id(
        &mut self,
        ctx: &egui::Context,
        icon_id: &str,
    ) -> Option<egui::TextureHandle> {
        // same icon id in different mods can be different art;
        // nested maps so a hit needs no key allocation
        if let Some(cached) = self
            .icon_cache
            .get(&self.item_source)
            .and_then(|by_id| by_id.get(icon_id))
        {
            // hits and misses alike: a missing icon must not rescan
            // every icon in the game on every frame
            return cached.clone();
        }
        let key = (self.item_source, icon_id.to_owned());
        let texture = (|| {
            let forge = self.forge.as_ref()?;
            let mod_data = match self.item_source {
                Some(i) => forge.mods.get(i).unwrap_or(&forge.game),
                None => &forge.game,
            };
            let rgba = icon_rgba_by_id(icon_id, mod_data, &forge.game)?;
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [rgba.width as usize, rgba.height as usize],
                &rgba.pixels,
            );
            Some(ctx.load_texture(
                format!("icon-{:?}-{}", key.0, key.1),
                image,
                egui::TextureOptions::LINEAR,
            ))
        })();
        self.icon_cache
            .entry(key.0)
            .or_default()
            .insert(key.1, texture.clone());
        texture
    }

    fn replace_icon(&mut self, item: &ModItem) {
        let Some(mod_index) = self.item_source else {
            return;
        };
        let Some(icon_id) = item.icon_id() else {
            return;
        };
        let Some(file) = rfd::FileDialog::new()
            .set_title(self.t("ui_replace_icon"))
            .add_filter(
                "Images",
                &["png", "dds", "jpg", "jpeg", "tga", "bmp", "webp"],
            )
            .pick_file()
        else {
            return;
        };
        let bytes = match std::fs::read(&file) {
            Ok(b) => b,
            Err(e) => {
                self.error(e.to_string());
                return;
            }
        };
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // icons are UI textures: BC7 via the Unknown profile
        let result = modforge_core::image::import_texture(
            &name,
            &bytes,
            Some(modforge_core::image::FormatProfile::Unknown),
        );
        let Some(dds) = result.converted_dds() else {
            self.error(result.summary());
            return;
        };
        let forge = self.forge_mut();
        let m = &mut forge.mods[mod_index];
        let path = modforge_core::model::ItemPath::new(
            Some(&format!("{}.pak", m.id)),
            &format!("Libs/UI/Textures/Icons/{}.dds", icon_id.to_lowercase()),
        );
        m.icons.retain(|i| i.path != path);
        m.icons.push(modforge_core::model::Icon {
            data: dds.to_vec(),
            path,
        });
        if let Some(by_id) = self.icon_cache.get_mut(&self.item_source) {
            by_id.remove(&icon_id);
            by_id.remove(&icon_id.to_lowercase());
        }
        self.success_key("ui_icon_replaced", &[&icon_id]);
    }

    fn toggle_starting_inventory(&mut self, item: &ModItem) {
        let Some(mod_index) = self.item_source else {
            self.warn_key("ui_starting_inventory_not_in_mod", &[]);
            return;
        };
        let forge = self.forge();
        if forge.user_config.game_dir.trim().is_empty() {
            self.warn_key("ui_starting_inventory_not_in_mod", &[]);
            return;
        }
        let Some(name) = item.attr_string("Name") else {
            self.warn_key("ui_starting_inventory_not_in_mod", &[]);
            return;
        };
        let folder = mod_folder(&forge.user_config.game_dir, &forge.mods[mod_index].id);
        let mut names = starting_inventory_read(&folder);
        let added = !names.contains(&name);
        let key = if added {
            "ui_starting_inventory_added"
        } else {
            "ui_starting_inventory_removed"
        };
        let message = self.tf(key, &[&name]);
        if added {
            names.push(name);
        } else {
            names.retain(|n| n != &name);
        }
        let _ = starting_inventory_write(&folder, &names);
        self.success(message);
    }

    // ── Localization browser ──────────────────────────────────────────────

    fn lang_page(&mut self, ui: &mut egui::Ui) {
        // Languages other than configured+English load on demand.
        if self.lang_source.is_none() {
            if let Some(forge) = &mut self.forge {
                forge.ensure_game_language(self.lang_choice);
            }
        }
        header(ui, &self.t("ui_local_loaded"));
        ui.horizontal(|ui| {
            ui.label(self.t("ui_mod"));
            let mut source = self.lang_source;
            self.mod_selector(ui, "lang_mod", &mut source, true);
            self.lang_source = source;
            ui.label(self.t("ui_lang"));
            language_selector(ui, "lang_choice", &mut self.lang_choice);
            ui.label(self.t("ui_type"));
            egui::ComboBox::from_id_salt("lang_type")
                .selected_text(self.lang_type_filter.label())
                .show_ui(ui, |ui| {
                    for filter in [LangTypeFilter::All, LangTypeFilter::OnlyWithItem]
                        .into_iter()
                        .chain(LANG_ATTR_HINTS.iter().copied().map(LangTypeFilter::Attr))
                    {
                        if ui
                            .selectable_label(self.lang_type_filter == filter, filter.label())
                            .clicked()
                        {
                            self.lang_type_filter = filter;
                        }
                    }
                });
            let hint = self.t("ui_search_keys_or_values");
            search_field(ui, &mut self.lang_search, &hint, 240.0, Some("lang_search"));
        });
        ui.add_space(8.0);
        self.ensure_lang_entries();
        let Some((lang_key, entries)) = self.lang_cache.take() else {
            return;
        };
        ui.horizontal_top(|ui| {
            let list_width = (ui.available_width() * 0.55).max(320.0);
            ui.vertical(|ui| {
                ui.set_width(list_width);
                if entries.is_empty() {
                    muted_label(
                        ui,
                        self.tf(
                            "ui_no_localization_data",
                            &[self.lang_choice.display_name()],
                        ),
                    );
                }
                // Virtualized rows: base-game localization is tens of
                // thousands of entries; laying out even 2000 labels per
                // frame made this page run at ~2fps. Only the visible
                // rows exist as widgets now.
                let mut clicked: Option<usize> = None;
                vscroll_min("lang_list", 320.0, self.page_list_height(150.0)).show_rows(
                    ui,
                    22.0,
                    entries.len(),
                    |ui, range| {
                        for idx in range {
                            let (key, _value, _related) = &entries[idx];
                            let selected = self
                                .lang_selected
                                .as_ref()
                                .is_some_and(|(k, _, _)| k == key);
                            if ui
                                .selectable_label(
                                    selected,
                                    egui::RichText::new(key).monospace().size(12.0),
                                )
                                .clicked()
                            {
                                clicked = Some(idx);
                            }
                        }
                    },
                );
                if let Some(idx) = clicked {
                    self.lang_selected = Some(entries[idx].clone());
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                // take instead of cloning the row (related list and
                // all) every frame; restored below
                let selected = self.lang_selected.take();
                if let Some((key, value, related)) = &selected {
                    ui.label(egui::RichText::new(key.as_str()).strong().monospace());
                    ui.add_space(6.0);
                    ui.label(value.as_str());
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(self.t("ui_copy_key")).clicked() {
                            ui.ctx().copy_text(key.clone());
                            self.success_key("ui_copied_key", &[key.as_str()]);
                        }
                        if ui.button(self.t("ui_copy_value")).clicked() {
                            ui.ctx().copy_text(value.clone());
                            self.success_key("ui_copied_value", &[]);
                        }
                        if ui.button(self.t("ui_edit_lang")).clicked() {
                            self.open_lang_editor_standalone(key.clone(), value.clone());
                        }
                    });
                    if !related.is_empty() {
                        ui.add_space(8.0);
                        // Same shape as item Related: collapsed by
                        // default, opens to every referencing row.
                        related_section(ui, related.len(), ("lang_related", key.as_str()), |ui| {
                            for (attr, class, label, id) in related {
                                if related_row(ui, class, label, &format!("{attr} · {id}")) {
                                    if let Some(item) = self.find_item(class, id) {
                                        self.item_source = self.lang_source;
                                        self.page = Page::Items;
                                        self.select_item(item);
                                    }
                                }
                            }
                        });
                    }
                } else {
                    muted_label(ui, self.t("ui_select_entry"));
                }
                if self.lang_selected.is_none() {
                    self.lang_selected = selected;
                }
            });
        });
        if self.lang_cache.is_none()
            && lang_key.0 == self.items_generation
            && lang_key.1 == self.lang_source
            && lang_key.2 == self.lang_choice
            && lang_key.3 == self.lang_type_filter
            && lang_key.4 == self.lang_search
        {
            self.lang_cache = Some((lang_key, entries));
        }
    }

    fn find_item(&self, class: &str, id: &str) -> Option<ModItem> {
        let forge = self.forge.as_ref()?;
        let sources: Vec<&Vec<ModItem>> = match self.lang_source {
            Some(i) => vec![
                &forge.mods.get(i).unwrap_or(&forge.game).items,
                &forge.game.items,
            ],
            None => vec![&forge.game.items],
        };
        sources
            .into_iter()
            .flatten()
            .find(|item| item.entry.class == class && item.id == id)
            .cloned()
    }

    fn ensure_lang_entries(&mut self) {
        if self.lang_cache.as_ref().is_some_and(|(key, _)| {
            key.0 == self.items_generation
                && key.1 == self.lang_source
                && key.2 == self.lang_choice
                && key.3 == self.lang_type_filter
                && key.4 == self.lang_search
        }) {
            return;
        }
        let key = (
            self.items_generation,
            self.lang_source,
            self.lang_choice,
            self.lang_type_filter,
            self.lang_search.clone(),
        );
        let entries = self.build_lang_entries();
        self.lang_cache = Some((key, entries));
    }

    fn build_lang_entries(&self) -> Vec<crate::app::LangRow> {
        let data = self.source_data(self.lang_source);
        let Some(map) = data.localizations.get(&self.lang_choice) else {
            return Vec::new();
        };
        // every row referencing each key, for the Related section
        let mut by_key: std::collections::HashMap<
            String,
            Vec<(String, &'static str, String, String)>,
        > = std::collections::HashMap::new();
        for item in &data.items {
            for (attr, key) in item.lang_keys() {
                by_key.entry(key).or_default().push((
                    attr.to_owned(),
                    item.entry.class,
                    item.display_label(),
                    item.id.clone(),
                ));
            }
        }
        let needle = self.lang_search.to_lowercase();
        let mut out: Vec<crate::app::LangRow> = map
            .iter()
            .filter(|(k, v)| {
                needle.is_empty()
                    || k.to_lowercase().contains(&needle)
                    || v.to_lowercase().contains(&needle)
            })
            .map(|(k, v)| (k.clone(), v.clone(), by_key.remove(k).unwrap_or_default()))
            .filter(|(_, _, related)| match self.lang_type_filter {
                LangTypeFilter::All => true,
                LangTypeFilter::OnlyWithItem => !related.is_empty(),
                LangTypeFilter::Attr(hint) => related.iter().any(|(attr, _, _, _)| attr == hint),
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    // ── Archive ───────────────────────────────────────────────────────────

    fn archive_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_archive_title"));
        muted_label(ui, self.t("ui_archive_description"));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            for (mode, label) in [
                (
                    ArchiveMode::Decompress,
                    self.t("ui_archive_mode_decompress"),
                ),
                (ArchiveMode::Compress, self.t("ui_archive_mode_compress")),
            ] {
                if ui
                    .selectable_label(self.archive.mode == mode, label)
                    .clicked()
                    && self.archive.mode != mode
                {
                    self.archive = ArchiveState {
                        mode,
                        ..Default::default()
                    };
                }
            }
        });
        ui.add_space(10.0);
        let compress = self.archive.mode == ArchiveMode::Compress;
        card(ui, "", |ui| {
            ui.label(if compress {
                self.t("ui_archive_input_hint_compress")
            } else {
                self.t("ui_archive_input_hint_decompress")
            });
            ui.horizontal(|ui| {
                ui.monospace(&self.archive.input);
                if ui.button(self.t("ui_browse")).clicked() {
                    if compress {
                        if let Some(p) = pick_folder() {
                            self.archive.input = p.display().to_string();
                        }
                    } else if let Some(p) = pick_file("Archive", &["pak", "zip"]) {
                        if modforge_core::pak::is_zip_like(&p) {
                            self.archive.input = p.display().to_string();
                        } else {
                            self.warn_key("ui_archive_not_archive", &[&p.display().to_string()]);
                        }
                    }
                }
            });
            ui.add_space(10.0);
            ui.label(if compress {
                self.t("ui_archive_output_hint_compress")
            } else {
                self.t("ui_archive_output_hint_decompress")
            });
            ui.horizontal(|ui| {
                ui.monospace(&self.archive.output);
                if ui.button(self.t("ui_browse")).clicked() {
                    if compress {
                        if let Some(p) = PathPick::Save("PAK", &["pak", "zip"]).run() {
                            let mut path = p.display().to_string();
                            let lo = path.to_lowercase();
                            if !modforge_core::util::ends_with_ignore_case(&lo, ".pak")
                                && !modforge_core::util::ends_with_ignore_case(&lo, ".zip")
                            {
                                path.push_str(".pak");
                            }
                            self.archive.output = path;
                        }
                    } else if let Some(p) = pick_folder() {
                        self.archive.output = p.display().to_string();
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            let ready = !self.archive.input.is_empty() && !self.archive.output.is_empty();
            if ui
                .add_enabled(
                    ready && self.busy.is_none(),
                    egui::Button::new(self.t("ui_go")),
                )
                .clicked()
            {
                self.run_archive();
            }
            if let Some(out) = &self.archive.done_output {
                if ui.button(self.t("ui_open_folder")).clicked() {
                    let dir: std::borrow::Cow<'_, std::path::Path> = if out.is_dir() {
                        out.as_path().into()
                    } else {
                        out.parent()
                            .map(|p| p.to_path_buf())
                            .unwrap_or_default()
                            .into()
                    };
                    open_in_file_manager(&dir);
                }
            }
            if ui.button(self.t("ui_back")).clicked() {
                self.navigate_back();
            }
        });
    }

    fn run_archive(&mut self) {
        if self.busy.is_some() {
            return;
        }
        let state = self.archive.clone();
        self.archive.done_output = Some(PathBuf::from(&state.output));
        let success_text = self.tf(
            "ui_archive_success",
            &[match state.mode {
                ArchiveMode::Compress => "Compress",
                ArchiveMode::Decompress => "Decompress",
            }],
        );
        let fail_text = format!(
            "{}\n{}",
            self.t("ui_archive_failed"),
            self.t("ui_archive_failed_reason")
        );
        self.spawn_job("ui_loading", move |tx| {
            let input = PathBuf::from(&state.input);
            let output = PathBuf::from(&state.output);
            let result = match state.mode {
                ArchiveMode::Compress => modforge_core::pak::pack_folder(&input, &output, |_| true),
                ArchiveMode::Decompress => {
                    modforge_core::pak::unpack_archive(&input, &output, |_| true, true).map(|_| ())
                }
            };
            let outcome = match result {
                Ok(()) => Ok(format!(
                    "{success_text}\n{}\n→ {}",
                    state.input, state.output
                )),
                Err(e) => Err(format!("{fail_text}\n{e}")),
            };
            let _ = tx.send(JobMsg::ArchiveDone(outcome));
        });
    }

    // ── Image convert ─────────────────────────────────────────────────────

    // ── KCD converter ─────────────────────────────────────────────────────

    fn kcd_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_kcd_title"));
        if let Some(first) = dropped_files(ui).first() {
            self.kcd.input = first.display().to_string();
        }
        card(ui, "", |ui| {
            // Exporter (split DDS -> TIFF/PNG) / Importer (reverse), and
            // the image format toggle that applies to both directions.
            let exporter_label = self.t("ui_kcd_exporter");
            let importer_label = self.t("ui_kcd_importer");
            ui.horizontal(|ui| {
                ui.selectable_value(
                    &mut self.kcd.direction,
                    modforge_core::image::KcdDirection::Exporter,
                    exporter_label,
                );
                ui.selectable_value(
                    &mut self.kcd.direction,
                    modforge_core::image::KcdDirection::Importer,
                    importer_label,
                );
                ui.separator();
                ui.selectable_value(
                    &mut self.kcd.format,
                    modforge_core::image::KcdRasterFormat::Tiff,
                    "TIFF",
                );
                ui.selectable_value(
                    &mut self.kcd.format,
                    modforge_core::image::KcdRasterFormat::Png,
                    "PNG",
                );
            });
            ui.add_space(8.0);
            let (file_label, folder_label) = (self.t("ui_kcd_file"), self.t("ui_kcd_folder"));
            ui.label(self.t(
                if self.kcd.direction == modforge_core::image::KcdDirection::Importer {
                    "ui_kcd_input_import_label"
                } else {
                    "ui_kcd_input_label"
                },
            ));
            let input_pick = if self.kcd.direction == modforge_core::image::KcdDirection::Importer {
                PathPick::File("TIFF/PNG", &["tif", "tiff", "png"])
            } else {
                PathPick::File("DDS", &["dds"])
            };
            path_edit_row(
                ui,
                None,
                &mut self.kcd.input,
                520.0,
                &[(&file_label, input_pick), (&folder_label, PathPick::Folder)],
            );
            ui.add_space(8.0);
            ui.label(self.t(
                if self.kcd.direction == modforge_core::image::KcdDirection::Importer {
                    "ui_kcd_output_import_label"
                } else {
                    "ui_kcd_output_label"
                },
            ));
            let output_pick = if self.kcd.direction == modforge_core::image::KcdDirection::Importer
            {
                PathPick::Save("DDS", &["dds"])
            } else if self.kcd.format == modforge_core::image::KcdRasterFormat::Png {
                PathPick::Save("PNG", &["png"])
            } else {
                PathPick::Save("TIFF", &["tif", "tiff"])
            };
            path_edit_row(
                ui,
                None,
                &mut self.kcd.output,
                520.0,
                &[
                    (&file_label, output_pick),
                    (&folder_label, PathPick::Folder),
                ],
            );
            ui.add_space(10.0);
            section_label(ui, self.t("ui_kcd_options"));
            let kcd_labels = [
                self.t(
                    if self.kcd.direction == modforge_core::image::KcdDirection::Importer {
                        "ui_kcd_save_combined"
                    } else {
                        "ui_kcd_save_raw"
                    },
                ),
                self.t("ui_kcd_separate_gloss"),
                self.t("ui_kcd_delete_source"),
                self.t("ui_kcd_recursive"),
                self.t("ui_kcd_remember_paths"),
            ];
            for (flag, text) in [
                &mut self.kcd.save_raw,
                &mut self.kcd.separate_gloss,
                &mut self.kcd.delete_source,
                &mut self.kcd.recursive,
                &mut self.kcd.remember_paths,
            ]
            .into_iter()
            .zip(&kcd_labels)
            {
                ui.checkbox(flag, text);
            }
        });
        if ui
            .add_enabled(
                self.busy.is_none(),
                egui::Button::new(self.t("ui_kcd_convert")),
            )
            .clicked()
        {
            self.run_kcd_convert();
        }
        ui.add_space(10.0);
        card(ui, &self.t("ui_kcd_log"), |ui| {
            vscroll("kcd_log", 240.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for line in &self.kcd_log {
                        ui.label(egui::RichText::new(line).monospace().size(12.0));
                    }
                });
        });
    }

    fn run_kcd_convert(&mut self) {
        if self.busy.is_some() {
            return;
        }
        let prefs_path = self.forge().config_dir.join("kcd-converter.properties");
        let _ = self.kcd.save(&prefs_path);
        if self.kcd.input.trim().is_empty() || self.kcd.output.trim().is_empty() {
            self.warn_key("ui_kcd_missing_paths", &[]);
            return;
        }
        let prefs = self.kcd.clone();
        self.kcd_log.clear();
        let texts = (
            self.t("ui_kcd_log_starting"),
            self.tf("ui_kcd_log_input", &[&prefs.input]),
            self.tf("ui_kcd_log_output", &[&prefs.output]),
            self.t("ui_kcd_log_done"),
        );
        self.spawn_job("ui_loading", move |tx| {
            let mut log = vec![texts.0, texts.1, texts.2];
            let input = PathBuf::from(&prefs.input);
            let output = PathBuf::from(&prefs.output);
            let mut opts = modforge_core::tex::convert::Options {
                save_raw_dds: prefs.save_raw,
                separate_gloss: prefs.separate_gloss,
                delete_sources: prefs.delete_source,
                format: match prefs.format {
                    modforge_core::image::KcdRasterFormat::Png => {
                        modforge_core::tex::convert::ImageFormat::Png
                    }
                    modforge_core::image::KcdRasterFormat::Tiff => {
                        modforge_core::tex::convert::ImageFormat::Tiff
                    }
                },
                ..Default::default()
            };
            let result: Result<Vec<String>, String> = (|| {
                if input.is_dir() {
                    let results =
                        if prefs.direction == modforge_core::image::KcdDirection::Importer {
                            modforge_core::tex::convert::import_batch(
                                &input,
                                Some(&output),
                                &opts,
                                prefs.recursive,
                            )
                        } else {
                            modforge_core::tex::convert::batch(
                                &input,
                                Some(&output),
                                &opts,
                                prefs.recursive,
                            )
                        }
                        .map_err(|e| e.to_string())?;
                    let mut lines = Vec::new();
                    let mut failed = 0;
                    for (file, r) in &results {
                        match r {
                            Ok(_) => lines.push(format!("ok    {}", file.display())),
                            Err(e) => {
                                failed += 1;
                                lines.push(format!("FAIL  {}: {e}", file.display()));
                            }
                        }
                    }
                    if failed > 0 {
                        return Err(format!("{failed} file(s) failed"));
                    }
                    Ok(lines)
                } else if input.is_file() {
                    let out_ext = output
                        .extension()
                        .map(|e| e.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    let single_file =
                        if prefs.direction == modforge_core::image::KcdDirection::Importer {
                            out_ext == "dds"
                        } else {
                            out_ext == "tif" || out_ext == "tiff" || out_ext == "png"
                        };
                    opts.output = if single_file {
                        modforge_core::tex::convert::Output::File(output)
                    } else {
                        modforge_core::tex::convert::Output::Dir(output)
                    };
                    let written =
                        if prefs.direction == modforge_core::image::KcdDirection::Importer {
                            modforge_core::tex::convert::import(&input, &opts)
                        } else {
                            modforge_core::tex::convert::convert(&input, &opts)
                        }
                        .map_err(|e| e.to_string())?;
                    Ok(written
                        .iter()
                        .map(|p| format!("wrote {}", p.display()))
                        .collect())
                } else {
                    Err(format!(
                        "Input path is not a file or a directory: {}",
                        prefs.input
                    ))
                }
            })();
            let outcome = match result {
                Ok(lines) => {
                    log.extend(lines);
                    log.push(texts.3);
                    Ok(log)
                }
                Err(e) => {
                    log.push(format!("ERROR: {e}"));
                    Err(log)
                }
            };
            let _ = tx.send(JobMsg::KcdDone(outcome));
        });
    }

    // ── Loadouts ──────────────────────────────────────────────────────────

    /// One loadout column (available/active): heading + selectable
    /// rows; returns the double-clicked mod id, if any.
    fn loadout_list(
        ui: &mut egui::Ui,
        title: String,
        width: f32,
        height: f32,
        id_salt: &'static str,
        rows: &[(&str, &str)],
        selected: &mut Option<String>,
    ) -> Option<String> {
        let mut double_clicked = None;
        ui.vertical(|ui| {
            ui.set_width(width);
            section_label(ui, title);
            vscroll(id_salt, height).show(ui, |ui| {
                for (id, name) in rows {
                    let is_selected = selected.as_deref() == Some(*id);
                    let resp = ui.selectable_label(is_selected, format!("{name} ({id})"));
                    if resp.clicked() {
                        *selected = Some((*id).to_owned());
                    }
                    if resp.double_clicked() {
                        double_clicked = Some((*id).to_owned());
                    }
                }
            });
        });
        double_clicked
    }

    fn loadouts_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_loadouts"));
        ui.horizontal(|ui| {
            combo_value(
                ui,
                "loadout_slot",
                self.loadout_slot.label(),
                &mut self.loadout_slot,
                LoadoutSlot::ALL.map(|slot| (slot, slot.label())),
            );
            if ui.button(self.t("ui_loadout_save")).clicked() {
                let path = self.forge().config_dir.join("loadouts.properties");
                match self.loadouts.save(&path) {
                    Ok(()) => {
                        self.success_key("ui_loadout_saved", &[]);
                    }
                    Err(e) => {
                        self.error_key("ui_loadout_save_failed", &[&e.to_string()]);
                    }
                }
            }
            if primary_button(ui, &self.t("ui_loadout_apply")).clicked() {
                self.apply_loadout();
            }
            if ui.button(self.t("ui_loadout_clear")).clicked() {
                let slot = self.loadout_slot;
                self.loadouts.clear(slot);
            }
        });
        ui.add_space(10.0);
        let slot = self.loadout_slot;
        let active: Vec<String> = self.loadouts.get(slot).to_vec();
        // Field borrow (not forge()) so the closure below can still
        // mutably borrow the loadout selection fields.
        let forge_mods: &[ModData] = match &self.forge {
            Some(forge) => &forge.mods,
            None => &[],
        };
        let available: Vec<(&str, &str)> = forge_mods
            .iter()
            .filter(|m| !active.contains(&m.id))
            .map(|m| (m.id.as_str(), m.name.as_str()))
            .collect();
        let active_rows: Vec<(&str, &str)> = active
            .iter()
            .map(|id| {
                let name = forge_mods
                    .iter()
                    .find(|m| &m.id == id)
                    .map_or(id.as_str(), |m| m.name.as_str());
                (id.as_str(), name)
            })
            .collect();
        let (avail_title, active_title) =
            (self.t("ui_loadout_available"), self.t("ui_loadout_active"));
        let button_labels = [
            self.t("ui_loadout_add"),
            self.t("ui_loadout_remove"),
            self.t("ui_loadout_up"),
            self.t("ui_loadout_down"),
        ];
        let list_width = (self.page_width * 0.34).clamp(300.0, 560.0);
        let list_height = self.page_list_height(260.0);
        // Actions applied after the closure: rows borrow the mod
        // list, so the closure itself must not mutate `self`.
        let mut add_id: Option<String> = None;
        let mut remove_id: Option<String> = None;
        let mut move_delta = 0isize;
        ui.horizontal_top(|ui| {
            if let Some(id) = Self::loadout_list(
                ui,
                avail_title,
                list_width,
                list_height,
                "loadout_avail",
                &available,
                &mut self.loadout_available_sel,
            ) {
                add_id = Some(id);
            }
            ui.vertical(|ui| {
                ui.add_space(40.0);
                if ui.button(&button_labels[0]).clicked() {
                    add_id = self.loadout_available_sel.clone();
                }
                if ui.button(&button_labels[1]).clicked() {
                    remove_id = self.loadout_active_sel.clone();
                }
                if ui.button(&button_labels[2]).clicked() {
                    move_delta = -1;
                }
                if ui.button(&button_labels[3]).clicked() {
                    move_delta = 1;
                }
            });
            if let Some(id) = Self::loadout_list(
                ui,
                active_title,
                list_width,
                list_height,
                "loadout_active",
                &active_rows,
                &mut self.loadout_active_sel,
            ) {
                remove_id = Some(id);
            }
        });
        if let Some(id) = add_id {
            self.loadouts.add(slot, &id);
        }
        if let Some(id) = remove_id {
            self.loadouts.remove(slot, &id);
        }
        if move_delta != 0 {
            if let Some(id) = &self.loadout_active_sel {
                self.loadouts.move_by(slot, id, move_delta);
            }
        }
        ui.add_space(10.0);
        self.ensure_loadout_buff_sums(&active);
        let buffs_title = self.t("ui_loadout_buffs");
        // Plain borrow of the cache: the card closure only reads it.
        let sums: &[modforge_core::mods::BuffParamSum] = self
            .loadout_sums_cache
            .as_ref()
            .map_or(&[], |(_, _, sums)| sums.as_slice());
        card(ui, &buffs_title, |ui| {
            if sums.is_empty() {
                muted_label(ui, "—");
            }
            for sum in sums {
                ui.label(
                    egui::RichText::new(format!(
                        "{}{}{}",
                        sum.key,
                        sum.operation.as_char(),
                        modforge_core::util::format_double(sum.value)
                    ))
                    .monospace(),
                );
            }
        });
    }

    fn ensure_loadout_buff_sums(&mut self, active: &[String]) {
        if let Some((generation, ids, _)) = &self.loadout_sums_cache {
            if *generation == self.items_generation && ids.as_slice() == active {
                return;
            }
        }
        let sums = self.compute_loadout_buff_sums(active);
        self.loadout_sums_cache = Some((self.items_generation, active.to_vec(), sums));
    }

    fn compute_loadout_buff_sums(
        &self,
        active: &[String],
    ) -> Vec<modforge_core::mods::BuffParamSum> {
        let forge = self.forge();
        let mut params = Vec::new();
        for id in active {
            if let Some(m) = forge.mods.iter().find(|m| &m.id == id) {
                for item in &m.items {
                    for attr in item.attributes() {
                        if let modforge_core::model::AttrValue::BuffParams(list) = &attr.value {
                            for p in list {
                                if let modforge_core::model::BuffParam::Op { key, op, value } = p {
                                    params.push((key.clone(), *op, *value));
                                }
                            }
                        }
                    }
                }
            }
        }
        modforge_core::mods::aggregate_buff_params(params)
    }

    fn apply_loadout(&mut self) {
        let Some(game_dir) = self.game_dir_or_warn() else {
            return;
        };
        let slot = self.loadout_slot;
        let ids: Vec<String> = self.loadouts.get(slot).to_vec();
        // empty loadout applies as "delete mod_order.txt" (alphabetical)
        let invalid = invalid_mod_ids(ids.iter().map(String::as_str));
        if !invalid.is_empty() {
            self.error_key("ui_loadout_invalid_ids", &[&invalid.join(", ")]);
            return;
        }
        // roadmap: conflict-check the active loadout when writing mod_order.txt
        {
            let only: std::collections::BTreeSet<String> = ids.iter().cloned().collect();
            let roots = vec![(mods_dir(&game_dir), modforge_core::conflicts::Source::Local)];
            let resolver = |_: modforge_core::conflicts::Source,
                            folder: &str,
                            dir: &std::path::Path| {
                modforge_core::conflicts::manifest_name(dir).unwrap_or_else(|| folder.to_owned())
            };
            let scan = modforge_core::conflicts::scan_only(&roots, &only, &resolver);
            if !scan.conflicts.is_empty() {
                let n = scan.conflicts.len();
                self.warn_key("ui_loadout_conflicts", &[&n.to_string()]);
            }
        }
        match write_mod_order(&mods_dir(&game_dir), &ids) {
            Ok(_) => {
                self.success_key("ui_loadout_applied", &[slot.label()]);
            }
            Err(e) => {
                self.error_key("ui_loadout_apply_failed", &[&e.to_string()]);
            }
        }
    }

    // ── Conflicts ─────────────────────────────────────────────────────────

    fn conflicts_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_conflicts"));
        ui.horizontal(|ui| {
            let lookup_label = self.t("ui_conflicts_lookup_names");
            ui.checkbox(&mut self.conflict_prefs.lookup_workshop_names, lookup_label);
            if ui
                .add_enabled(
                    self.busy.is_none(),
                    egui::Button::new(self.t("ui_conflicts_scan")),
                )
                .clicked()
            {
                self.start_conflict_scan();
            }
            let has_scan = self.conflict_scan.is_some();
            if ui
                .add_enabled(
                    has_scan,
                    egui::Button::new(self.t("ui_conflicts_whitelist")),
                )
                .clicked()
            {
                let mut labels: Vec<String> = self
                    .conflict_scan
                    .iter()
                    .flat_map(|s| s.mod_labels.iter())
                    .chain(&self.conflict_prefs.whitelist)
                    .cloned()
                    .collect();
                labels.sort();
                labels.dedup();
                let entries = labels
                    .into_iter()
                    .map(|l| {
                        let selected = self.conflict_prefs.whitelist.contains(&l);
                        (l, selected)
                    })
                    .collect();
                self.modal = Some(Modal::Whitelist { entries });
            }
            if ui
                .add_enabled(has_scan, egui::Button::new(self.t("ui_conflicts_export")))
                .clicked()
            {
                self.export_conflict_report();
            }
        });
        ui.add_space(10.0);
        if let Some(report) = &self.conflict_report {
            ui.horizontal(|ui| {
                for (label, value) in [
                    (self.t("ui_conflicts_mods"), report.mods_scanned.to_string()),
                    (
                        self.t("ui_conflicts_found"),
                        format!("{} / {}", report.conflicting_mods, report.conflicting_files),
                    ),
                    (
                        self.t("ui_conflicts_hidden"),
                        report.hidden_files.to_string(),
                    ),
                ] {
                    card(ui, "", |ui| {
                        muted_small(ui, label);
                        ui.label(egui::RichText::new(value).size(22.0).strong());
                    });
                }
            });
        }
        card(ui, "", |ui| {
            vscroll("merge_preview", self.page_list_height(300.0)).show(ui, |ui| {
                ui.label(
                    egui::RichText::new(&self.conflict_text)
                        .monospace()
                        .size(12.0),
                );
            });
        });
    }

    fn start_conflict_scan(&mut self) {
        if self.busy.is_some() {
            return;
        }
        let config_dir = self.forge().config_dir.clone();
        let Some(game_dir) = self.game_dir_or_warn() else {
            return;
        };
        let _ = self
            .conflict_prefs
            .save(&config_dir.join("conflict-checker.properties"));
        let lookup = self.conflict_prefs.lookup_workshop_names;
        let titles_path = config_dir.join("workshop-titles.properties");
        self.spawn_job("ui_conflicts_scanning", move |tx| {
            let game = PathBuf::from(&game_dir);
            let mut roots = vec![(mods_dir(&game_dir), modforge_core::conflicts::Source::Local)];
            if let Some(ws) = modforge_core::conflicts::workshop_dir(&game) {
                roots.push((ws, modforge_core::conflicts::Source::Workshop));
            }
            let titles = std::sync::Mutex::new(if lookup {
                modforge_core::conflicts::WorkshopTitles::with_http(titles_path)
            } else {
                modforge_core::conflicts::WorkshopTitles::load(titles_path)
            });
            let resolver =
                |source: modforge_core::conflicts::Source, folder: &str, dir: &std::path::Path| {
                    if let Some(name) = modforge_core::conflicts::manifest_name(dir) {
                        return name;
                    }
                    if source == modforge_core::conflicts::Source::Workshop {
                        if let Ok(mut t) = titles.lock() {
                            if let Some(title) = t.title(folder) {
                                return title;
                            }
                        }
                        return format!("Workshop {folder}");
                    }
                    folder.to_owned()
                };
            let scan = modforge_core::conflicts::scan(&roots, &resolver);
            if let Ok(mut t) = titles.lock() {
                t.flush();
            }
            let _ = tx.send(JobMsg::ConflictScan(Box::new(scan)));
        });
    }

    fn export_conflict_report(&mut self) {
        let Some(report) = &self.conflict_report else {
            return;
        };
        let stamp =
            modforge_core::util::timestamp(modforge_core::util::TimestampPrecision::Seconds);
        let default_name = format!("KCD2_Conflicts_{stamp}.txt");
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("Text", &["txt"])
            .save_file()
        {
            let text = modforge_core::conflicts::report_now(report);
            match std::fs::write(&path, text) {
                Ok(()) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.success_key("ui_conflicts_exported", &[&name]);
                }
                Err(e) => self.error(e.to_string()),
            }
        }
    }

    // ── Settings ──────────────────────────────────────────────────────────

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_settings"));
        let (user_hint, auto_label, nexus_hint) = (
            self.t("ui_username_placeholder"),
            self.t("ui_load_game_data_startup"),
            self.t("ui_nexus_dir_placeholder"),
        );
        card(ui, "", |ui| {
            egui::Grid::new("settings_form")
                .num_columns(3)
                .spacing([12.0, 12.0])
                .show(ui, |ui| {
                    ui.label(self.t("ui_game_directory"));
                    wide_text(
                        ui,
                        &mut self.settings.game_dir,
                        "e.g. C:/SteamLibrary/…/KingdomComeDeliverance2",
                    );
                    if ui.button(self.t("ui_browse")).clicked() {
                        if let Some(p) = pick_folder() {
                            self.settings.game_dir = p.display().to_string();
                            let problems = game_dir_problems(&self.settings.game_dir);
                            if modforge_core::paths::is_mods_only_workspace(
                                &self.settings.game_dir,
                            ) {
                                self.warn(
                                    "Mods-only folder: browsing/editing mods works,                                      base-game data is unavailable"
                                        .to_owned(),
                                );
                            } else if let Some(first) = problems.first() {
                                let problem = self.t(first);
                                self.error_key("ui_gamedir_invalid", &[&problem]);
                            } else {
                                self.success_key("ui_gamedir_set", &[]);
                            }
                        }
                    }
                    ui.end_row();
                    ui.label("");
                    if ui.button("Detect via Steam").clicked() {
                        match modforge_core::steam::detect_game_dir() {
                            Some(dir) => {
                                self.settings.game_dir = dir.display().to_string();
                                self.success_key("ui_gamedir_set", &[]);
                            }
                            None => {
                                self.warn("KCD2 not found in any Steam library".to_owned());
                            }
                        }
                    }
                    ui.label("");
                    ui.end_row();
                    let author_label = self.t("ui_author_name");
                    grid_row(
                        ui,
                        author_label,
                        |ui| wide_text(ui, &mut self.settings.user_name, &user_hint),
                        |ui| {
                            ui.label("");
                        },
                    );
                    let language_label = self.t("ui_language");
                    grid_row(
                        ui,
                        language_label,
                        |ui| language_selector(ui, "settings_lang", &mut self.settings.language),
                        |ui| {
                            ui.label("");
                        },
                    );
                    grid_row(
                        ui,
                        "",
                        |ui| {
                            ui.checkbox(&mut self.settings.auto_load, &auto_label);
                        },
                        |ui| {
                            ui.label("");
                        },
                    );
                    ui.label("");
                    ui.checkbox(
                        &mut self.settings.load_all_icons,
                        "Load all icons (off: only the placeholder fallback icon)",
                    )
                    .on_hover_text(
                        "Scanning every UI texture out of the game/mod paks and keeping \
                         it in RAM. Turn off to save memory/startup time; items then \
                         show no icon except the placeholder fallback.",
                    );
                    ui.label("");
                    ui.end_row();
                    ui.label(self.t("ui_nexus_dir"));
                    wide_text(ui, &mut self.settings.nexus_dir, &nexus_hint);
                    let browse_label = self.t("ui_browse");
                    path_pick_button(
                        ui,
                        &browse_label,
                        &mut self.settings.nexus_dir,
                        PathPick::Folder,
                    );
                    ui.end_row();
                });
        });
        ui.horizontal(|ui| {
            if primary_button(ui, &self.t("ui_settings_save")).clicked() {
                self.save_settings();
            }
            if ui.button(self.t("ui_refresh_all")).clicked() {
                self.reload_all();
            }
        });
        ui.add_space(12.0);
        // Bug reports: point at the log file and make its path
        // copyable in one click.
        ui.horizontal(|ui| {
            ui.label("Log file (attach to bug reports):");
            ui.label(
                egui::RichText::new(self.log.path().display().to_string())
                    .monospace()
                    .color(MUTED),
            );
            if ui.button("Copy path").clicked() {
                ui.ctx().copy_text(self.log.path().display().to_string());
                self.success("Log path copied".to_owned());
            }
        });
        ui.add_space(12.0);
        self.settings_update_and_usage(ui);
    }

    /// Update-check opt-out + Trash/Backups disk usage. Both read
    /// from disk once and cache in `App` (the usage walk must not
    /// run per frame over what can be gigabytes of paks).
    fn settings_update_and_usage(&mut self, ui: &mut egui::Ui) {
        let config_dir = self.forge().config_dir.clone();
        let state_file = config_dir.join("update-check.properties");
        let enabled = *self
            .update_check_enabled
            .get_or_insert_with(|| modforge_core::update::enabled(&state_file));
        let env_off = modforge_core::update::env_disabled();
        ui.horizontal(|ui| {
            let mut checked = enabled && !env_off;
            let resp = ui.add_enabled(
                !env_off,
                egui::Checkbox::new(&mut checked, self.t("ui_update_check")),
            );
            if resp.changed() {
                match modforge_core::update::set_enabled(&state_file, checked) {
                    Ok(()) => self.update_check_enabled = Some(checked),
                    Err(e) => self.error(e.to_string()),
                }
            }
            if env_off {
                muted_label(ui, self.t("ui_update_check_env"));
            }
        });
        let (trash, backups) = *self.settings_usage.get_or_insert_with(|| {
            (
                modforge_core::util::dir_usage(&config_dir.join("Trash")),
                modforge_core::util::dir_usage(&config_dir.join("Backups")),
            )
        });
        let usage = |u: (u64, usize)| {
            format!(
                "{} ({} file(s))",
                modforge_core::util::human_bytes(u.0),
                u.1
            )
        };
        ui.horizontal(|ui| {
            ui.label(self.tf("ui_trash_usage", &[&usage(trash)]));
            if ui
                .add_enabled(trash.1 > 0, egui::Button::new(self.t("ui_empty_trash")))
                .clicked()
            {
                let title = self.t("ui_empty_trash");
                let body = self.t("ui_empty_trash_confirm");
                self.confirm(title, body, ConfirmAction::EmptyTrash);
            }
        });
        ui.horizontal(|ui| {
            ui.label(self.tf("ui_backups_usage", &[&usage(backups)]));
            if ui
                .add_enabled(backups.1 > 0, egui::Button::new(self.t("ui_clear_backups")))
                .clicked()
            {
                let title = self.t("ui_clear_backups");
                let body = self.t("ui_clear_backups_confirm");
                self.confirm(title, body, ConfirmAction::ClearBackups);
            }
            if ui.button(self.t("ui_refresh")).clicked() {
                self.settings_usage = None;
            }
        });
    }

    fn save_settings(&mut self) {
        if let Some(problem) = author_name_problem(&self.settings.user_name) {
            self.error_key(&problem, &[]);
            return;
        }
        let problems = game_dir_problems(&self.settings.game_dir);
        if !self.settings.game_dir.trim().is_empty()
            && !modforge_core::paths::is_mods_only_workspace(&self.settings.game_dir)
        {
            if let Some(first) = problems.first() {
                let problem = self.t(first);
                self.error_key("ui_gamedir_invalid", &[&problem]);
                return;
            }
        }
        let game_dir_changed = self
            .forge
            .as_ref()
            .is_some_and(|f| f.user_config.game_dir != self.settings.game_dir.trim());
        let icons_changed = self
            .forge
            .as_ref()
            .is_some_and(|f| f.user_config.load_all_icons != self.settings.load_all_icons);
        let Some(forge) = self.forge.as_mut() else {
            return;
        };
        forge.user_config.game_dir = self.settings.game_dir.trim().to_owned();
        forge.user_config.user_name = self.settings.user_name.trim().to_owned();
        forge.user_config.nexus_mods_dir = self.settings.nexus_dir.trim().to_owned();
        forge.user_config.language = self.settings.language;
        forge.user_config.auto_load_game_data = self.settings.auto_load;
        forge.user_config.load_all_icons = self.settings.load_all_icons;
        let _ = forge.save_user_config();
        self.lang_choice = self.settings.language;
        self.success_key("ui_settings_saved", &[]);
        if game_dir_changed || icons_changed {
            // loaded mods belong to the old install / icon set is
            // stale; reload everything (also clears the icon cache)
            self.reload_all();
        }
    }

    fn reload_all(&mut self) {
        if self.busy.is_some() {
            return;
        }
        // take the forge out, reload on a thread, swap back;
        // RestoreForge so a panic mid-reload installs a minimal
        // forge instead of leaving the splash up forever
        if let Some(mut forge) = self.forge.take() {
            self.spawn_job_with_recovery(
                "ui_loading",
                crate::app::JobRecovery::RestoreForge,
                move |tx| {
                    forge.reload();
                    let _ = tx.send(JobMsg::Reloaded(Box::new(forge)));
                },
            );
        }
    }

    fn import_table_diff(&mut self, index: usize) {
        let Some(folder) = rfd::FileDialog::new()
            .set_title("Folder with modified tables (XML or paks)")
            .pick_folder()
        else {
            return;
        };
        let forge = self.forge();
        if forge.game.items.is_empty() {
            self.warn("Base game data not loaded — set game folder and reload first".to_owned());
            return;
        }
        let modified = modforge_core::services::load_modified_tables(&folder);
        if modified.is_empty() {
            self.warn("No table rows found in that folder".to_owned());
            return;
        }
        let diff = modforge_core::services::diff_table_rows(&modified, &forge.game.items);
        let count = diff.len();
        let forge = self.forge_mut();
        if let Some(m) = forge.mods.get_mut(index) {
            m.add_items(diff);
        }
        self.mark_unexported(index);
        self.success(format!(
            "Imported {count} changed row(s) from {} modified",
            modified.len()
        ));
    }

    fn audio_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_audio"));
        muted_label(ui, "Browse and play .ogg voiceover/audio files. Export packs Localization/Dialog into <Language>.pak.");
        ui.horizontal(|ui| {
            if ui.button("Open folder…").clicked() {
                if let Some(dir) = pick_folder() {
                    self.scan_audio_dir(dir);
                }
            }
            if ui.button("Open file…").clicked() {
                if let Some(file) = pick_file("Audio", &["ogg", "wav", "mp3"]) {
                    self.play_audio(&file);
                    self.audio.files = vec![file];
                    self.audio.filter_cache = None;
                }
            }
            if self.audio.sink.as_ref().is_some_and(|s| !s.empty()) && ui.button("⏹ Stop").clicked()
            {
                if let Some(sink) = &self.audio.sink {
                    sink.stop();
                }
                self.audio.playing = None;
            }
            search_field(ui, &mut self.audio.search, "filter", 220.0, None);
        });
        if let Some(dir) = &self.audio.dir {
            muted_small(
                ui,
                format!("{} ({} files)", dir.display(), self.audio.files.len()),
            );
        }
        ui.add_space(8.0);
        // Filtered indices cached by search text: cloning every
        // path and lowercasing each one per frame was the cost.
        if !self
            .audio
            .filter_cache
            .as_ref()
            .is_some_and(|(search, _)| *search == self.audio.search)
        {
            let needle = self.audio.search.clone();
            let indices: Vec<usize> = self
                .audio
                .files
                .iter()
                .enumerate()
                .filter(|(_, f)| {
                    needle.is_empty()
                        || modforge_core::util::contains_ignore_case(&f.to_string_lossy(), &needle)
                })
                .map(|(i, _)| i)
                .collect();
            self.audio.filter_cache = Some((needle, indices));
        }
        // Disjoint plain borrows: rows only read files/playing and
        // defer the play click, so no Rc is needed to span the closure.
        let list_height = self.page_list_height(170.0);
        let AudioState {
            files: audio_files,
            filter_cache,
            playing: audio_playing,
            ..
        } = &self.audio;
        let files: &[usize] = filter_cache.as_ref().map_or(&[], |(_, indices)| indices);
        let mut play: Option<usize> = None;
        vscroll_min("audio_list", 320.0, list_height).show_rows(
            ui,
            24.0,
            files.len(),
            |ui, range| {
                for &idx in &files[range] {
                    let file = &audio_files[idx];
                    ui.horizontal(|ui| {
                        let playing = audio_playing.as_ref() == Some(file);
                        if ui.button(if playing { "⏸" } else { "▶" }).clicked() {
                            play = Some(idx);
                        }
                        ui.label(file.file_name().map_or_else(
                            || std::borrow::Cow::Owned(file.display().to_string()),
                            |n| n.to_string_lossy(),
                        ));
                        ui.label(
                            egui::RichText::new(file.to_string_lossy().as_ref())
                                .color(MUTED)
                                .size(11.0),
                        );
                    });
                }
            },
        );
        if let Some(idx) = play {
            let file = self.audio.files[idx].clone();
            self.play_audio(&file);
        }
    }

    fn scan_audio_dir(&mut self, dir: PathBuf) {
        let mut files = Vec::new();
        modforge_core::pak::collect_files(&dir, &mut files);
        files.retain(|f| {
            f.extension().is_some_and(|e| {
                e.eq_ignore_ascii_case("ogg")
                    || e.eq_ignore_ascii_case("wav")
                    || e.eq_ignore_ascii_case("mp3")
            })
        });
        files.sort();
        self.audio.files = files;
        self.audio.filter_cache = None;
        self.audio.dir = Some(dir);
    }

    fn play_audio(&mut self, file: &std::path::Path) {
        use rodio::Source as _;
        if self.audio.stream.is_none() {
            match rodio::OutputStream::try_default() {
                Ok((stream, handle)) => {
                    self.audio.sink = rodio::Sink::try_new(&handle).ok();
                    self.audio.stream = Some(stream);
                }
                Err(e) => {
                    self.error(format!("No audio output: {e}"));
                    return;
                }
            }
        }
        let Some(sink) = &self.audio.sink else {
            self.error("No audio output".to_owned());
            return;
        };
        sink.stop();
        match std::fs::File::open(file)
            .map(std::io::BufReader::new)
            .and_then(|r| rodio::Decoder::new(r).map_err(std::io::Error::other))
        {
            Ok(source) => {
                sink.append(source.convert_samples::<f32>());
                sink.play();
                self.audio.playing = Some(file.to_path_buf());
            }
            Err(e) => self.error(format!("Cannot play {}: {e}", file.display())),
        }
    }

    /// Refresh analysis/summary/active/commented caches if the
    /// document changed since last frame.
    fn config_snapshot(&mut self) {
        let hash = self.config_doc.as_ref().map(cfg_doc_hash);
        if self.config_cache.hash == hash {
            return;
        }
        // Reset doc-derived caches; catalog/categories are keyed by
        // the dump hash, not the document, so they survive.
        let cache = &mut self.config_cache;
        *cache = ConfigCache {
            hash,
            catalog_key: cache.catalog_key.take(),
            categories_key: cache.categories_key,
            categories: std::mem::take(&mut cache.categories),
            entries: std::mem::take(&mut cache.entries),
            ..Default::default()
        };
        let Some(doc) = &self.config_doc else {
            return;
        };
        let analysis = doc.analysis();
        // Summary derived from the one analysis pass (doc.summary()
        // would run analysis a second time).
        let mut summary = cfg::CfgSummary::default();
        for (line, a) in doc.lines.iter().zip(&analysis) {
            match line {
                cfg::CfgLine::Setting { .. } => {
                    summary.active_settings += 1;
                    summary.duplicate_keys +=
                        usize::from(a.duplicate == cfg::DuplicateState::Effective);
                    summary.duplicate_lines +=
                        usize::from(a.duplicate == cfg::DuplicateState::Shadowed);
                }
                cfg::CfgLine::Bind { .. } => summary.binds += 1,
                cfg::CfgLine::Raw(_) => {}
            }
            summary.empty_values += usize::from(a.empty_value);
            summary.commented_settings += usize::from(a.commented_key.is_some());
        }
        self.config_cache.summary = summary;
        // Match CfgDocument::commented_keys exactly, including its
        // raw-line fallback for semicolon settings inside block
        // comments (analysis only parses those as plain settings).
        self.config_cache.commented = doc
            .lines
            .iter()
            .zip(&analysis)
            .filter_map(|(line, a)| {
                a.commented_key
                    .as_deref()
                    .map(std::borrow::Cow::Borrowed)
                    .or_else(|| match line {
                        cfg::CfgLine::Raw(text) => {
                            cfg::commented_setting(text).map(|(key, _)| key.into())
                        }
                        _ => None,
                    })
            })
            .map(|key| key.to_ascii_lowercase())
            .collect();
        self.config_cache.active_counts = doc.active_key_counts();
        self.config_cache.analysis = analysis;
    }

    fn ensure_config_filtered(&mut self) {
        self.config_snapshot();
        if self.config_cache.filtered_key.as_ref().is_some_and(|key| {
            key.0 == self.config_search
                && key.1 == self.config_issues_only
                && key.2 == self.config_duplicates_only
        }) {
            return;
        }
        let search = self.config_search.to_ascii_lowercase();
        let analysis = &self.config_cache.analysis;
        let filtered: Vec<usize> = match &self.config_doc {
            Some(doc) => doc
                .lines
                .iter()
                .enumerate()
                .filter(|(i, line)| {
                    let a = &analysis[*i];
                    if self.config_duplicates_only && !a.duplicate.is_duplicate() {
                        return false;
                    }
                    if self.config_issues_only && !cfg_line_has_issue(line, a) {
                        return false;
                    }
                    search.is_empty() || cfg_line_matches(line, a, &search)
                })
                .map(|(i, _)| i)
                .collect(),
            None => Vec::new(),
        };
        self.config_cache.filtered_key = Some((
            self.config_search.clone(),
            self.config_issues_only,
            self.config_duplicates_only,
        ));
        self.config_cache.filtered = filtered;
    }

    fn ensure_config_groups(&mut self) {
        self.config_snapshot();
        if self.config_cache.groups.is_none() {
            self.config_cache.groups = Some(
                self.config_doc
                    .as_ref()
                    .map(|doc| doc.duplicate_groups())
                    .unwrap_or_default(),
            );
        }
    }

    fn config_dump_hash(&self) -> u64 {
        fnv_hash(self.config_dump.iter().flat_map(|d| {
            [
                d.name.as_bytes(),
                d.value().unwrap_or_default().as_bytes(),
                if d.is_command() { &b"c"[..] } else { &b"v"[..] },
            ]
        }))
    }

    fn ensure_config_categories(&mut self) {
        let dump_hash = self.config_dump_hash();
        if self.config_cache.categories_key == dump_hash && !self.config_cache.categories.is_empty()
        {
            return;
        }
        let mut categories: Vec<&'static str> = Vec::new();
        let mut push = |category: &'static str| {
            if !categories.contains(&category) {
                categories.push(category);
            }
        };
        for info in cfg::cvar_catalog() {
            push(info.category.as_str());
        }
        for dump in &self.config_dump {
            push(cfg::cvar_category(&dump.name));
        }
        drop(push);
        categories.sort();
        self.config_cache.categories_key = dump_hash;
        self.config_cache.categories = categories;
    }

    fn ensure_config_catalog_entries(&mut self) {
        let dump_hash = self.config_dump_hash();
        if self.config_cache.catalog_key.as_ref().is_some_and(|key| {
            key.0 == self.config_catalog_search
                && key.1 == self.config_catalog_category
                && key.2 == dump_hash
        }) {
            return;
        }
        let search = self.config_catalog_search.to_ascii_lowercase();
        let category_filter = self.config_catalog_category;
        let mut entries: Vec<ConfigCatalogEntry> = Vec::new();
        for info in cfg::cvar_catalog() {
            if category_filter.is_some_and(|c| info.category != c) {
                continue;
            }
            if !info.matches(&search) {
                continue;
            }
            entries.push(ConfigCatalogEntry {
                key: info.key.as_str().into(),
                category: info.category.as_str().into(),
                description: info.description.as_str().into(),
                kind: info.value_kind_label(),
                is_command: false,
            });
        }
        for dump in &self.config_dump {
            if cfg::cvar_info(&dump.name).is_some() {
                continue;
            }
            let category = cfg::cvar_category(&dump.name);
            if category_filter.is_some_and(|c| category != c) {
                continue;
            }
            let description: std::borrow::Cow<'static, str> = if dump.is_command() {
                "Console command from imported dump.".into()
            } else {
                format!(
                    "Cvar from imported dump; captured value {}.",
                    dump.value().unwrap_or_default()
                )
                .into()
            };
            if !search.is_empty()
                && !modforge_core::util::contains_ignore_case(&dump.name, &search)
                && !modforge_core::util::contains_ignore_case(category, &search)
                && !modforge_core::util::contains_ignore_case(&description, &search)
            {
                continue;
            }
            entries.push(ConfigCatalogEntry {
                key: dump.name.clone().into(),
                category: category.into(),
                description,
                kind: if dump.is_command() {
                    "Command"
                } else {
                    "Imported cvar"
                },
                is_command: dump.is_command(),
            });
        }
        entries.sort_by_cached_key(|entry| entry.key.to_ascii_lowercase());
        self.config_cache.catalog_key = Some((
            self.config_catalog_search.clone(),
            self.config_catalog_category,
            dump_hash,
        ));
        self.config_cache.entries = entries;
    }

    fn config_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_config"));
        ui.horizontal_wrapped(|ui| {
            for name in ["user.cfg", "autoexec.cfg"] {
                if ui.button(format!("Game {name}")).clicked() {
                    let path = self.forge.as_ref().and_then(|f| {
                        (!f.user_config.game_dir.trim().is_empty())
                            .then(|| PathBuf::from(&f.user_config.game_dir).join(name))
                    });
                    match path {
                        Some(path) => self.open_config(path),
                        None => self.warn_key("ui_loadout_no_gamedir", &[]),
                    }
                }
            }
            let current_mod_label = self.edit_mod.and_then(|index| {
                self.forge
                    .as_ref()
                    .and_then(|f| f.mods.get(index))
                    .map(|m| format!("Current mod mod.cfg ({})", m.id))
            });
            if let Some(label) = current_mod_label {
                if ui.button(label).clicked() {
                    let path = self.edit_mod.and_then(|index| {
                        self.forge.as_ref().and_then(|f| {
                            (!f.user_config.game_dir.trim().is_empty()).then(|| {
                                mod_folder(&f.user_config.game_dir, &f.mods[index].id)
                                    .join("mod.cfg")
                            })
                        })
                    });
                    match path {
                        Some(path) => self.open_config(path),
                        None => self.warn_key("ui_loadout_no_gamedir", &[]),
                    }
                }
            }
            if ui.button("Open .cfg file…").clicked() {
                if let Some(file) = pick_file("Config", &["cfg"]) {
                    self.open_config(file);
                }
            }
            if ui
                .button("Load cvar dump…")
                .on_hover_text(
                    "Import consolecommandsandvars.txt from the game's DumpCommandsVars command. \
                     This adds every cvar/command from your exact game build, with flags.",
                )
                .clicked()
            {
                if let Some(file) = pick_file("Cvar dump", &["txt", "cfg"]) {
                    match std::fs::read_to_string(&file) {
                        Ok(text) => {
                            self.config_dump = cfg::parse_cvar_dump(&text);
                            let count = self.config_dump.len();
                            self.config_dump_path = Some(file);
                            self.success(format!("Loaded {count} cvars/commands from dump"));
                        }
                        Err(e) => self.error(format!("Cannot read dump: {e}")),
                    }
                }
            }
            if self.config_doc.is_some() {
                if primary_button(ui, "Save").clicked() {
                    self.save_config();
                }
                let reload_label = if self.config_dirty {
                    "Reload / discard"
                } else {
                    "Reload"
                };
                if ui.button(reload_label).clicked() {
                    if let Some(path) = self.config_path.take() {
                        self.config_doc = Some(cfg::CfgDocument::load(&path));
                        self.config_path = Some(path);
                        self.config_dirty = false;
                        self.config_reset_selection();
                    }
                }
            }
        });
        muted_small(ui, "Documented values are states with documented meanings. Suggested values/ranges are \
                 editing guidance, not hard engine limits: an undocumented value may be accepted, \
                 ignored or clamped by game code. Duplicate active keys are red; the last assignment wins.");
        if self.config_path.is_none() {
            muted_label(
                ui,
                "Open a cfg file to edit it. You can still browse the English cvar catalog below.",
            );
            self.config_catalog(ui);
            return;
        }
        ui.label(
            egui::RichText::new(format!(
                "{}{}",
                self.config_path
                    .as_ref()
                    .map_or_else(|| "<no file>".to_owned(), |p| p.display().to_string()),
                if self.config_dirty { "  (unsaved)" } else { "" }
            ))
            .color(if self.config_dirty { WARNING } else { MUTED })
            .size(12.0),
        );
        if self.config_doc.is_none() {
            return;
        }
        self.config_snapshot();
        let summary = self.config_cache.summary.clone();
        let line_count = self.config_doc.as_ref().map_or(0, |d| d.lines.len());
        ui.horizontal_wrapped(|ui| {
            cfg_badge(
                ui,
                &format!("{} active settings", summary.active_settings),
                ACCENT,
            );
            if summary.duplicate_keys > 0 {
                cfg_badge(
                    ui,
                    &format!(
                        "{} duplicate keys ({} extra lines)",
                        summary.duplicate_keys, summary.duplicate_lines
                    ),
                    CFG_RED,
                );
                if ui
                    .button(if self.config_merge_open {
                        "Hide duplicate merge"
                    } else {
                        "Merge duplicates…"
                    })
                    .on_hover_text(
                        "Git-diff style merge: pick the surviving line/value per key, with context",
                    )
                    .clicked()
                {
                    self.config_merge_open = !self.config_merge_open;
                }
                if ui
                    .button("Clear duplicates (keep last)")
                    .on_hover_text(
                        "Remove every earlier duplicate assignment. The last assignment is the effective one.",
                    )
                    .clicked()
                {
                    self.config_clear_duplicates();
                }
            }
            cfg_badge_if(
                ui,
                summary.empty_values,
                &format!("{} empty values", summary.empty_values),
                WARNING,
            );
            cfg_badge_if(
                ui,
                summary.commented_settings,
                &format!("{} commented settings", summary.commented_settings),
                WARNING,
            );
            cfg_badge_if(ui, summary.binds, &format!("{} binds", summary.binds), SUCCESS);
            if let Some(dump_path) = &self.config_dump_path {
                cfg_badge(
                    ui,
                    &format!(
                        "dump: {} entries ({})",
                        self.config_dump.len(),
                        dump_path.display()
                    ),
                    SUCCESS,
                );
            }
        });
        if self.config_merge_open {
            // Take the groups out: merge needs &mut self, so a plain
            // borrow of the cache cannot span it. Restored unless a
            // doc edit refreshed the cache in the meantime (snapshot
            // reset also drops stale groups on the next ensure).
            self.ensure_config_groups();
            let groups = self.config_cache.groups.take().unwrap_or_default();
            if let Some(mut doc) = self.config_doc.take() {
                self.config_duplicate_merge(ui, &mut doc, &groups);
                self.config_doc = Some(doc);
            }
            if self.config_cache.groups.is_none() {
                self.config_cache.groups = Some(groups);
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Filter file:");
            search_field(
                ui,
                &mut self.config_search,
                "key, value, comment, description…",
                320.0,
                Some("config_search"),
            );
            ui.checkbox(&mut self.config_issues_only, "Issues only");
            ui.checkbox(&mut self.config_duplicates_only, "Duplicates only");
            ui.checkbox(
                &mut self.config_add_comments,
                "Add explanation comments from catalog",
            );
        });

        self.ensure_config_filtered();
        // Disjoint plain borrows: filtered/analysis read the cache
        // while rows edit config_doc in place; actions are deferred.
        let filtered: &[usize] = &self.config_cache.filtered;
        let analysis: &[cfg::CfgLineAnalysis] = &self.config_cache.analysis;
        muted_small(
            ui,
            format!("Showing {} of {} lines", filtered.len(), line_count),
        );

        #[derive(Clone)]
        enum RowAction {
            Select(usize),
            Remove(usize),
            CommentOut(usize),
            Enable(usize),
        }
        let mut action: Option<RowAction> = None;
        let mut changed = false;
        let selected = self.config_selected;
        // Full-width rows: field widths scale with the window instead
        // of the old fixed 250/150/240 that left half a wide screen
        // empty and squeezed comments.
        let page_width = self.page_width;
        let key_width = (page_width * 0.26).clamp(220.0, 440.0);
        let value_width = (page_width * 0.14).clamp(120.0, 280.0);
        let comment_width = (page_width - key_width - value_width - 300.0).clamp(180.0, 980.0);
        let config_list_height = self.page_list_height(330.0);
        if let Some(doc) = &mut self.config_doc {
            vscroll_min("config_lines", 320.0, config_list_height)
                .show_rows(ui, 30.0, filtered.len(), |ui, range| {
                    for &i in &filtered[range] {
                        let a = &analysis[i];
                        let line = &mut doc.lines[i];
                        let fill = if a.duplicate.is_duplicate() {
                            egui::Color32::from_rgba_unmultiplied(255, 60, 60, 34)
                        } else if a.empty_value {
                            egui::Color32::from_rgba_unmultiplied(249, 226, 175, 28)
                        } else if selected == Some(i) {
                            egui::Color32::from_rgba_unmultiplied(137, 180, 250, 30)
                        } else {
                            egui::Color32::TRANSPARENT
                        };
                        filled_frame(fill, 4.0, (4, 2))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    if small_hover_button(ui, format!("{}", i + 1), "Show details")
                                    {
                                        action = Some(RowAction::Select(i));
                                    }
                                    match line {
                                        cfg::CfgLine::Setting {
                                            key,
                                            value,
                                            comment,
                                        } => {
                                            let key_color = if a.duplicate.is_duplicate() {
                                                CFG_RED
                                            } else if cfg::cvar_info(key)
                                                .is_none()
                                            {
                                                WARNING
                                            } else {
                                                TEXT
                                            };
                                            if cfg_text_field(ui, key, key_width, key_color) {
                                                changed = true;
                                                action = Some(RowAction::Select(i));
                                            }
                                            ui.label("=");
                                            let value_color = if a.empty_value {
                                                WARNING
                                            } else {
                                                TEXT
                                            };
                                            if cfg_text_field(ui, value, value_width, value_color)
                                            {
                                                changed = true;
                                                action = Some(RowAction::Select(i));
                                            }
                                            if cfg_comment_field(ui, comment, comment_width) {
                                                changed = true;
                                            }
                                            cfg_duplicate_badge(ui, a);
                                            if a.empty_value {
                                                cfg_badge(ui, "empty", WARNING);
                                            }
                                            if small_hover_button(ui, ";", "Comment out")
                                            {
                                                action = Some(RowAction::CommentOut(i));
                                            }
                                        }
                                        cfg::CfgLine::Bind {
                                            key,
                                            command,
                                            comment,
                                        } => {
                                            cfg_badge(ui, "bind", ACCENT);
                                            if cfg_text_field(ui, key, 90.0, TEXT) {
                                                changed = true;
                                                action = Some(RowAction::Select(i));
                                            }
                                            if cfg_text_field(ui, command, 300.0, TEXT) {
                                                changed = true;
                                                action = Some(RowAction::Select(i));
                                            }
                                            if cfg_comment_field(ui, comment, 180.0) {
                                                changed = true;
                                            }
                                            if small_hover_button(ui, ";", "Comment out")
                                            {
                                                action = Some(RowAction::CommentOut(i));
                                            }
                                        }
                                        cfg::CfgLine::Raw(text) => {
                                            let color = if a.commented_key.is_some() {
                                                WARNING
                                            } else {
                                                MUTED
                                            };
                                            let width =
                                                (page_width - 190.0).clamp(420.0, 1800.0);
                                            if cfg_text_field(ui, text, width, color) {
                                                changed = true;
                                                action = Some(RowAction::Select(i));
                                            }
                                            if a.in_block_comment {
                                                cfg_badge(ui, "block comment", MUTED);
                                            }
                                            if a.commented_key.is_some() {
                                                cfg_badge(ui, "commented", WARNING);
                                                if small_hover_button(ui, "Enable", "Enable this setting (block-commented lines get an active copy after the block)")
                                                {
                                                    action = Some(RowAction::Enable(i));
                                                }
                                            }
                                        }
                                    }
                                    if small_hover_button(ui, "✕", "Delete line")
                                    {
                                        action = Some(RowAction::Remove(i));
                                    }
                                });
                            });
                    }
                });
        }
        if changed {
            self.config_dirty = true;
        }
        match action {
            Some(RowAction::Select(i)) => {
                self.config_selected = Some(i);
                self.config_selected_catalog = None;
            }
            Some(RowAction::Remove(i)) => {
                if self.config_edit(|doc| {
                    i < doc.lines.len() && {
                        doc.lines.remove(i);
                        true
                    }
                }) {
                    self.config_selected = None;
                }
            }
            Some(RowAction::CommentOut(i)) => {
                if self.config_edit(|doc| doc.comment_out(i)) {
                    self.config_selected = Some(i);
                }
            }
            Some(RowAction::Enable(i)) if self.config_edit(|doc| doc.enable_commented(i)) => {
                self.config_selected = Some(i);
                self.config_selected_catalog = None;
            }
            Some(RowAction::Enable(_)) | None => {}
        }
        ui.horizontal(|ui| {
            if ui.button("＋ Setting").clicked() {
                self.config_push_line(cfg::CfgLine::Setting {
                    key: "new_cvar".to_owned(),
                    value: String::new(),
                    comment: None,
                });
            }
            if ui.button("＋ Bind").clicked() {
                self.config_push_line(cfg::CfgLine::Bind {
                    key: "f9".to_owned(),
                    command: "t_scale 1".to_owned(),
                    comment: None,
                });
            }
            if ui.button("＋ Comment").clicked() {
                self.config_push_line(cfg::CfgLine::Raw("; comment".to_owned()));
            }
        });
        self.config_details(ui);
        self.config_catalog(ui);
    }

    /// Git-diff style duplicate merge: one hunk per duplicated key,
    /// only the competing lines shown (plus ±2 context lines on
    /// demand), pick the survivor/value/placement, delete or comment
    /// out the rest. Same-value groups are obvious and apply in bulk.
    fn config_duplicate_merge(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut cfg::CfgDocument,
        groups: &[cfg::CfgDuplicateGroup],
    ) {
        use cfg::{CfgDuplicateOthers, CfgDuplicatePlacement};
        if groups.is_empty() {
            ui.colored_label(SUCCESS, "No duplicates left.");
            return;
        }
        // Seed decisions: effective (last) line, same-value groups
        // count as resolved, differing groups need an explicit pick.
        for group in groups {
            let lower = group.key.to_ascii_lowercase();
            let Some(effective) = group.occurrences.last() else {
                continue;
            };
            let decision = self.config_merge_decisions.entry(lower).or_insert_with(|| {
                ConfigDuplicateDecision {
                    keep_index: effective.index,
                    use_last_position: false,
                    comment_others: false,
                    key: effective.key.clone(),
                    value: effective.value.clone(),
                    comment: effective.comment.clone().unwrap_or_default(),
                    explicit: group.same_value,
                }
            });
            if !group
                .occurrences
                .iter()
                .any(|occurrence| occurrence.index == decision.keep_index)
            {
                decision.keep_index = effective.index;
                decision.key.clone_from(&effective.key);
                decision.value.clone_from(&effective.value);
                match &effective.comment {
                    Some(comment) => decision.comment.clone_from(comment),
                    None => decision.comment.clear(),
                }
                decision.explicit = group.same_value;
            }
        }
        let same_count = groups.iter().filter(|group| group.same_value).count();
        let resolved_count = groups
            .iter()
            .filter(|group| {
                self.config_merge_decisions
                    .get(&group.key.to_ascii_lowercase())
                    .is_some_and(|decision| decision.explicit)
            })
            .count();
        #[derive(Clone)]
        enum MergeAction {
            ApplyGroup(String),
            ApplySame,
            ApplyResolved,
            Close,
        }
        let mut action: Option<MergeAction> = None;
        card(ui, "Merge duplicates", |ui| {
            muted_small(
                ui,
                "Pick the surviving line per key (green +), the rest are deleted or \
                     commented out (red −). Expand ± context to see the surrounding \
                     comments. Same-value duplicates are obvious; differing values need \
                     your pick. The merged key/value/comment below are editable, and a \
                     red line's comment can be taken or appended. Nothing is applied \
                     until you press an Apply button.",
            );
            ui.horizontal_wrapped(|ui| {
                if same_count > 0
                    && ui
                        .button(format!("Apply same-value merges ({same_count})"))
                        .clicked()
                {
                    action = Some(MergeAction::ApplySame);
                }
                if resolved_count > 0
                    && ui
                        .button(format!("Apply resolved merges ({resolved_count})"))
                        .clicked()
                {
                    action = Some(MergeAction::ApplyResolved);
                }
                if ui.button("Close").clicked() {
                    action = Some(MergeAction::Close);
                }
            });
            vscroll("config_duplicate_merge", self.page_list_height(430.0)).show(ui, |ui| {
                for group in groups {
                    let lower = group.key.to_ascii_lowercase();
                    let Some(decision) = self.config_merge_decisions.get_mut(&lower) else {
                        continue;
                    };
                    filled_frame(TITLEBAR, 8.0, (10, 8)).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(&group.key)
                                    .strong()
                                    .color(ACCENT)
                                    .monospace(),
                            );
                            if group.same_value {
                                cfg_badge(ui, "same value · obvious", SUCCESS);
                            } else {
                                cfg_badge(ui, "values differ · pick one", CFG_RED);
                            }
                            cfg_badge(ui, &format!("{} lines", group.occurrences.len()), MUTED);
                            if decision.explicit {
                                cfg_badge(ui, "resolved", SUCCESS);
                            }
                        });
                        for occurrence in &group.occurrences {
                            let selected = decision.keep_index == occurrence.index;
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
                                    if ui.radio(selected, "Keep").clicked() && !selected {
                                        let old = group
                                            .occurrences
                                            .iter()
                                            .find(|other| other.index == decision.keep_index);
                                        let comment_untouched = old.is_some_and(|old| {
                                            decision.comment
                                                == old.comment.as_deref().unwrap_or_default()
                                        });
                                        let key_untouched =
                                            old.is_some_and(|old| decision.key == old.key);
                                        let value_untouched =
                                            old.is_some_and(|old| decision.value == old.value);
                                        decision.keep_index = occurrence.index;
                                        if value_untouched {
                                            decision.value.clone_from(&occurrence.value);
                                        }
                                        if comment_untouched {
                                            match &occurrence.comment {
                                                Some(comment) => {
                                                    decision.comment.clone_from(comment);
                                                }
                                                None => decision.comment.clear(),
                                            }
                                        }
                                        if key_untouched {
                                            decision.key.clone_from(&occurrence.key);
                                        }
                                        decision.explicit = true;
                                    }
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{sign} {}: {}={}",
                                            occurrence.index + 1,
                                            occurrence.key,
                                            occurrence.value
                                        ))
                                        .color(color)
                                        .monospace(),
                                    );
                                    if let Some(comment) = &occurrence.comment {
                                        muted_small(ui, format!("; {comment}"));
                                        if small_hover_button(
                                            ui,
                                            "Use comment",
                                            "Put this line's comment on the merged line",
                                        ) {
                                            decision.comment.clone_from(comment);
                                            decision.explicit = true;
                                        }
                                        if !decision.comment.trim().is_empty()
                                            && decision.comment != *comment
                                            && small_hover_button(
                                                ui,
                                                "Append comment",
                                                "Append this comment to the merged comment",
                                            )
                                        {
                                            decision.comment = format!(
                                                "{} / {}",
                                                decision.comment.trim(),
                                                comment.trim()
                                            );
                                            decision.explicit = true;
                                        }
                                    }
                                    if occurrence.effective {
                                        cfg_badge(ui, "effective now", ACCENT);
                                    }
                                    let expanded =
                                        self.config_merge_expanded.contains(&occurrence.index);
                                    if small_hover_button(
                                        ui,
                                        if expanded {
                                            "− context"
                                        } else {
                                            "± context"
                                        },
                                        "Show 2 lines before/after (comments)",
                                    ) {
                                        if expanded {
                                            self.config_merge_expanded.remove(&occurrence.index);
                                        } else {
                                            self.config_merge_expanded.insert(occurrence.index);
                                        }
                                    }
                                });
                                if self.config_merge_expanded.contains(&occurrence.index) {
                                    let start = occurrence.index.saturating_sub(2);
                                    let end = (occurrence.index + 3).min(doc.lines.len());
                                    for (context_index, context_line) in
                                        doc.lines.iter().enumerate().skip(start).take(end - start)
                                    {
                                        let is_occurrence = context_index == occurrence.index;
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "  {:>4} │ {}",
                                                context_index + 1,
                                                context_line.render()
                                            ))
                                            .color(if is_occurrence { color } else { MUTED })
                                            .monospace()
                                            .size(12.0),
                                        );
                                    }
                                }
                            });
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Merged line:");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut decision.key)
                                        .desired_width(220.0),
                                )
                                .changed()
                            {
                                decision.explicit = true;
                            }
                            ui.label("=");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut decision.value)
                                        .desired_width(180.0),
                                )
                                .changed()
                            {
                                decision.explicit = true;
                            }
                            ui.label(";");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut decision.comment)
                                        .hint_text("comment (can come from a red line)")
                                        .desired_width(340.0),
                                )
                                .changed()
                            {
                                decision.explicit = true;
                            }
                            if !decision.comment.is_empty()
                                && small_hover_button(ui, "✕", "Clear merged comment")
                            {
                                decision.comment.clear();
                                decision.explicit = true;
                            }
                            ui.label(
                                egui::RichText::new(format!(
                                    "→ {}={}{}",
                                    decision.key,
                                    decision.value,
                                    if decision.comment.trim().is_empty() {
                                        String::new()
                                    } else if decision.comment.trim().starts_with("//")
                                        || decision.comment.trim().starts_with("--")
                                    {
                                        format!(" {}", decision.comment.trim())
                                    } else {
                                        format!(" ; {}", decision.comment.trim())
                                    }
                                ))
                                .color(SUCCESS)
                                .monospace()
                                .size(12.0),
                            );
                        });
                        ui.horizontal_wrapped(|ui| {
                            if radio_pair(
                                ui,
                                &mut decision.use_last_position,
                                "Keep chosen line here",
                                "Move value to last line",
                            ) {
                                decision.explicit = true;
                            }
                            if radio_pair(
                                ui,
                                &mut decision.comment_others,
                                "Delete others",
                                "Comment out others",
                            ) {
                                decision.explicit = true;
                            }
                            let key_valid = decision.key.trim().eq_ignore_ascii_case(&group.key);
                            if !key_valid {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "merged key must stay {} (case can differ)",
                                        group.key
                                    ))
                                    .color(CFG_RED)
                                    .size(12.0),
                                );
                            }
                            if ui
                                .add_enabled(key_valid, egui::Button::new("Apply this merge"))
                                .clicked()
                            {
                                action = Some(MergeAction::ApplyGroup(group.key.clone()));
                            }
                        });
                    });
                    ui.add_space(8.0);
                }
            });
        });
        let mut apply_keys: Vec<&str> = match &action {
            Some(MergeAction::ApplyGroup(key)) => vec![key.as_str()],
            Some(MergeAction::ApplySame) => groups
                .iter()
                .filter(|group| group.same_value)
                .map(|group| group.key.as_str())
                .collect(),
            Some(MergeAction::ApplyResolved) => groups
                .iter()
                .filter(|group| {
                    self.config_merge_decisions
                        .get(&group.key.to_ascii_lowercase())
                        .is_some_and(|decision| decision.explicit)
                })
                .map(|group| group.key.as_str())
                .collect(),
            Some(MergeAction::Close) => {
                self.config_merge_open = false;
                Vec::new()
            }
            None => Vec::new(),
        };
        // A hand-edited key that no longer names its cvar must not
        // silently skip that group (or clear every decision): stop
        // the whole batch and say which keys to fix.
        let invalid_keys: Vec<&str> = apply_keys
            .iter()
            .copied()
            .filter(|key| {
                self.config_merge_decisions
                    .get(&key.to_ascii_lowercase())
                    .is_some_and(|decision| !decision.key.trim().eq_ignore_ascii_case(key))
            })
            .collect();
        if !invalid_keys.is_empty() {
            self.warn(format!(
                "Merged key must stay the same cvar (case can differ): {}",
                invalid_keys.join(", ")
            ));
            apply_keys.clear();
        }
        if !apply_keys.is_empty() {
            let mut changed_lines = 0usize;
            let mut merged_keys = 0usize;
            // Reverse order: deleting later lines cannot shift the
            // indices of earlier groups still to be applied.
            for key in apply_keys.iter().rev() {
                let Some(decision) = self.config_merge_decisions.get(&key.to_ascii_lowercase())
                else {
                    continue;
                };
                let placement = if decision.use_last_position {
                    CfgDuplicatePlacement::KeepLastLine
                } else {
                    CfgDuplicatePlacement::KeepChosenLine
                };
                let others = if decision.comment_others {
                    CfgDuplicateOthers::CommentOut
                } else {
                    CfgDuplicateOthers::Delete
                };
                {
                    if let Some(changed) = doc.resolve_duplicate(
                        key,
                        decision.keep_index,
                        cfg::CfgDuplicateResolution {
                            key_override: Some(&decision.key),
                            value_override: Some(&decision.value),
                            comment_override: Some(Some(&decision.comment)),
                        },
                        placement,
                        others,
                    ) {
                        changed_lines += changed;
                        merged_keys += 1;
                    }
                }
            }
            if merged_keys > 0 {
                self.config_dirty = true;
                self.config_selected = None;
                self.config_clear_merge();
                self.success(format!(
                    "Merged {merged_keys} duplicate key(s), {changed_lines} line(s) removed/commented"
                ));
            } else {
                self.warn(
                    "Duplicate merge no longer matches the file — reopen the merge view".to_owned(),
                );
                self.config_clear_merge();
            }
        }
    }

    /// Presence of a key in the open file, from cache;
    /// None when no file is open.
    fn config_presence(&mut self, key: &str) -> Option<ConfigPresence> {
        self.config_doc.as_ref()?;
        self.config_snapshot();
        let lower = key.to_ascii_lowercase();
        Some(ConfigPresence {
            present: self.config_cache.active_counts.contains_key(&lower),
            commented: self.config_cache.commented.contains(&lower),
        })
    }

    fn config_details(&mut self, ui: &mut egui::Ui) {
        if let Some(key) = self.config_selected_catalog.take() {
            let presence = if self.config_doc.is_none() {
                None
            } else {
                self.config_presence(&key)
            };
            self.config_catalog_details(ui, &key, presence);
            if self.config_selected_catalog.is_none() {
                self.config_selected_catalog = Some(key);
            }
            return;
        }
        let selected = self.config_selected;
        let line_count = self.config_doc.as_ref().map_or(0, |d| d.lines.len());
        let Some(index) = selected.filter(|i| *i < line_count) else {
            muted_label(ui, "Select a line number or a catalog entry for details.");
            return;
        };
        self.config_snapshot();
        // Clone the one selected line, not the doc. Take the
        // analysis out: the card needs &mut self, so a plain borrow
        // of the cache cannot span it; restored below unless a doc
        // edit refreshed the cache in the meantime.
        let analysis = std::mem::take(&mut self.config_cache.analysis);
        let (Some(a), Some(line)) = (
            analysis.get(index),
            self.config_doc
                .as_ref()
                .and_then(|doc| doc.lines.get(index))
                .cloned(),
        ) else {
            if self.config_cache.analysis.is_empty() {
                self.config_cache.analysis = analysis;
            }
            return;
        };
        card(ui, "Details", |ui| match &line {
            cfg::CfgLine::Setting { key, value, .. } => {
                self.config_cvar_details(ui, key, Some((index, value, a)), None);
            }
            cfg::CfgLine::Bind { key, command, .. } => {
                ui.label(
                    egui::RichText::new(format!("bind {key} {command}"))
                        .strong()
                        .color(ACCENT),
                );
                ui.label(
                    "Binds a key to a console command/cvar assignment. The command runs when the key is pressed.",
                );
                if let Some(command_key) = command.split_whitespace().next() {
                    if cfg::cvar_info(command_key).is_some() {
                        ui.separator();
                        let presence = self.config_presence(command_key);
                        self.config_cvar_details(ui, command_key, None, presence);
                    }
                }
                ui.horizontal(|ui| {
                    copy_button(ui, "Copy bind", &format!("bind {key} {command}"));
                    if ui.button("Comment out").clicked() {
                        self.config_edit(|doc| doc.comment_out(index));
                    }
                });
            }
            cfg::CfgLine::Raw(text) => {
                if let Some(key) = &a.commented_key {
                    self.config_cvar_details(ui, key, Some((index, "", a)), None);
                    if ui.button("Enable commented setting").clicked() {
                        self.config_edit(|doc| doc.enable_commented(index));
                    }
                } else {
                    muted_label(ui, text.as_str());
                    ui.label("Comment/raw line. It is preserved exactly on save.");
                }
            }
        });
        if self.config_cache.analysis.is_empty() {
            self.config_cache.analysis = analysis;
        }
    }

    fn config_catalog_details(
        &mut self,
        ui: &mut egui::Ui,
        key: &str,
        presence: Option<ConfigPresence>,
    ) {
        card(ui, "Catalog details", |ui| {
            self.config_cvar_details(ui, key, None, presence);
        });
    }

    fn config_dump_entry(&self, key: &str) -> Option<&cfg::DumpedCvar> {
        self.config_dump
            .iter()
            .find(|d| d.name.eq_ignore_ascii_case(key))
    }

    fn config_cvar_details(
        &mut self,
        ui: &mut egui::Ui,
        key: &str,
        line_context: Option<(usize, &str, &cfg::CfgLineAnalysis)>,
        presence: Option<ConfigPresence>,
    ) {
        let info = cfg::cvar_info(key);
        // Extract what rendering needs, then drop the dump borrow
        // before &mut self calls below.
        let dump = self.config_dump_entry(key).map(|d| {
            (
                d.is_command(),
                d.value().map(str::to_owned),
                d.flags.join(", "),
                d.flags.iter().any(|f| f == "REQUIRE_APP_RESTART"),
                d.flags.iter().any(|f| f == "REQUIRE_LEVEL_RELOAD"),
                d.flags.iter().any(|f| f == "READONLY"),
            )
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(key).size(16.0).strong().color(ACCENT));
            if let Some(info) = info {
                cfg_badge(ui, &info.category, ACCENT);
                cfg_badge(ui, info.value_kind_label(), SUCCESS);
            } else if dump.is_some() {
                cfg_badge(ui, cfg::cvar_category(key), ACCENT);
                cfg_badge(ui, "from imported dump", SUCCESS);
            } else {
                cfg_badge(ui, "not in bundled catalog", WARNING);
            }
            if let Some((_, _, a)) = line_context {
                cfg_duplicate_badge(ui, a);
                if a.commented_key.is_some() {
                    cfg_badge(ui, "commented out", WARNING);
                }
            }
        });
        if let Some(info) = info {
            for line in info.detail_lines() {
                ui.label(line);
            }
        } else if dump.is_some() {
            ui.label(
                "No bundled English description yet. This entry came from your imported game dump, so its name/flags are exact for that build.",
            );
        } else {
            ui.label(
                "No bundled English description. It may be a newer/renamed cvar, a command, or a typo. Import a DumpCommandsVars dump to check it against your game build.",
            );
        }
        if let Some((is_command, value, flags, restart, reload, readonly)) = &dump {
            if *is_command {
                ui.label("Dump type: console command (not a cvar assignment).");
            } else {
                ui.label(format!(
                    "Dump value when captured: {} (not necessarily the default)",
                    value.as_deref().unwrap_or_default()
                ));
            }
            if !flags.is_empty() {
                ui.label(format!("Dump flags: {flags}"));
                if *restart {
                    ui.label(
                        egui::RichText::new("Changing this may require restarting the game.")
                            .color(WARNING),
                    );
                }
                if *reload {
                    ui.label(
                        egui::RichText::new("Changing this may require reloading the level.")
                            .color(WARNING),
                    );
                }
                if *readonly {
                    ui.colored_label(CFG_RED, "Dump marks this read-only.");
                }
            }
        }
        if let Some((index, value, a)) = line_context {
            if a.commented_key.is_none() {
                if let Some(info) = info {
                    for warning in info.warnings_for(value) {
                        ui.colored_label(WARNING, warning);
                    }
                } else if value.trim().is_empty() {
                    ui.label(
                        egui::RichText::new("Empty value: comment it out or give it a value.")
                            .color(WARNING),
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    if let Some(info) = info {
                        for choice in info
                            .documented_values
                            .iter()
                            .chain(info.suggested_values.iter())
                        {
                            let selected = choice.value.eq_ignore_ascii_case(value);
                            if ui
                                .selectable_label(
                                    selected,
                                    format!("{} = {}", choice.value, choice.meaning),
                                )
                                .clicked()
                            {
                                self.config_set_line_value(index, &choice.value);
                            }
                        }
                        if let Some(default) = &info.default_value {
                            if ui.button(format!("Default ({default})")).clicked() {
                                self.config_set_line_value(index, default);
                            }
                        }
                        if let Some(example) = &info.example {
                            let first = example.split(" / ").next().unwrap_or(example);
                            if ui.button(format!("Example ({first})")).clicked() {
                                self.config_set_line_value(index, first);
                            }
                        }
                    }
                    if let Ok(n) = value.trim().parse::<f64>() {
                        let step = cfg_numeric_step(value);
                        if ui.button(format!("−{}", cfg_format_number(step))).clicked() {
                            self.config_set_line_value(index, &cfg_format_number(n - step));
                        }
                        if ui.button(format!("+{}", cfg_format_number(step))).clicked() {
                            self.config_set_line_value(index, &cfg_format_number(n + step));
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    copy_button(ui, "Copy key", key);
                    copy_button(ui, "Copy value", value);
                    copy_button(ui, "Copy line", &format!("{key}={value}"));
                    if a.duplicate.is_duplicate()
                        && ui.button("Clear duplicates for this key").clicked()
                    {
                        self.config_clear_duplicates();
                    }
                    if ui.button("Comment out").clicked() {
                        self.config_edit(|doc| doc.comment_out(index));
                    }
                });
            }
        } else if let Some(presence) = presence {
            ui.horizontal_wrapped(|ui| {
                if presence.present {
                    cfg_badge(ui, "already in file", CFG_RED);
                    if ui.button("Jump to effective line").clicked() {
                        self.config_jump_to_key(key);
                    }
                } else if presence.commented {
                    cfg_badge(ui, "commented in file", WARNING);
                    if ui.button("Jump to commented line").clicked() {
                        self.config_jump_to_key(key);
                    }
                } else if ui.button("Add to file").clicked() {
                    self.config_add_catalog_entry(key);
                }
                copy_button(ui, "Copy key", key);
            });
        }
    }

    fn config_set_line_value(&mut self, index: usize, value: &str) {
        if let Some(doc) = &mut self.config_doc {
            if let Some(cfg::CfgLine::Setting { value: v, .. }) = doc.lines.get_mut(index) {
                v.clear();
                v.push_str(value);
                self.config_dirty = true;
            }
        }
    }

    fn config_jump_to_key(&mut self, key: &str) {
        let Some(doc) = &self.config_doc else {
            return;
        };
        let analysis = doc.analysis();
        let active = doc
            .lines
            .iter()
            .enumerate()
            .rev()
            .find(|(_, line)| {
                line.setting_key()
                    .is_some_and(|k| k.eq_ignore_ascii_case(key))
            })
            .map(|(i, _)| i);
        let commented = analysis
            .iter()
            .enumerate()
            .find(|(_, a)| {
                a.commented_key
                    .as_deref()
                    .is_some_and(|k| k.eq_ignore_ascii_case(key))
            })
            .map(|(i, _)| i);
        if let Some(index) = active.or(commented) {
            self.config_selected = Some(index);
            self.config_selected_catalog = None;
            self.config_search.clear();
            self.config_issues_only = false;
            self.config_duplicates_only = false;
        }
    }

    fn config_add_catalog_entry(&mut self, key: &str) {
        let info = cfg::cvar_info(key);
        let dump = self
            .config_dump_entry(key)
            .map(|d| (d.is_command(), d.value().map(str::to_owned)));
        let Some(doc) = &mut self.config_doc else {
            self.warn("Open a cfg file first".to_owned());
            return;
        };
        if doc.get(key).is_some() {
            self.warn(format!("{key} is already in the file"));
            return;
        }
        if dump.as_ref().is_some_and(|d| d.0) && info.is_none() {
            if self.config_add_comments {
                doc.lines.push(cfg::CfgLine::Raw(format!(
                    "; {key}: console command from imported dump"
                )));
            }
            doc.lines.push(cfg::CfgLine::Raw(key.to_owned()));
        } else {
            let value = info.map_or_else(
                || dump.and_then(|d| d.1).unwrap_or_default(),
                |info| info.add_value(),
            );
            if self.config_add_comments {
                if let Some(info) = info {
                    for line in info.detail_lines() {
                        doc.lines.push(cfg::CfgLine::Raw(format!("; {line}")));
                    }
                } else {
                    doc.lines.push(cfg::CfgLine::Raw(format!(
                        "; {key}: from imported cvar dump"
                    )));
                }
                doc.lines.push(cfg::CfgLine::Setting {
                    key: key.to_owned(),
                    value,
                    comment: None,
                });
            } else {
                let comment = info.map(|info| info.description.as_str());
                doc.set(key, &value, comment);
            }
        }
        self.config_selected = Some(doc.lines.len() - 1);
        self.config_selected_catalog = None;
        self.config_dirty = true;
    }

    fn config_catalog(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        header(ui, "Cvar catalog");
        muted_small(ui, "Bundled English details cover every configurable key in cleanup.cfg plus modding cvars. \
                 Load a DumpCommandsVars dump for every cvar/command in your exact game build. \
                 Entries already active in the file are red.");
        self.ensure_config_categories();
        // Disjoint plain borrows: categories read the cache while
        // the search/category/dump fields edit in place.
        let categories: &[&'static str] = &self.config_cache.categories;
        let catalog_search = &mut self.config_catalog_search;
        let catalog_category = &mut self.config_catalog_category;
        let config_dump = &mut self.config_dump;
        let config_dump_path = &mut self.config_dump_path;
        ui.horizontal_wrapped(|ui| {
            ui.label("Search catalog:");
            search_field(
                ui,
                catalog_search,
                "key, category, description…",
                320.0,
                Some("config_catalog_search"),
            );
            egui::ComboBox::from_id_salt("config_catalog_category")
                .selected_text(catalog_category.unwrap_or("All"))
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(catalog_category.is_none(), "All")
                        .clicked()
                    {
                        *catalog_category = None;
                    }
                    for category in categories {
                        if ui
                            .selectable_label(*catalog_category == Some(*category), *category)
                            .clicked()
                        {
                            *catalog_category = Some(*category);
                        }
                    }
                });
            if !config_dump.is_empty() && ui.button("Clear dump").clicked() {
                config_dump.clear();
                *config_dump_path = None;
            }
        });

        self.ensure_config_catalog_entries();
        muted_small(
            ui,
            format!("{} catalog entries", self.config_cache.entries.len()),
        );
        self.config_snapshot();
        // Plain borrows; row actions are deferred past the closure.
        let entries: &[ConfigCatalogEntry] = &self.config_cache.entries;
        let active_counts = &self.config_cache.active_counts;
        let commented_keys = &self.config_cache.commented;
        #[derive(Clone)]
        enum CatalogAction {
            Details(String),
            Add(String),
            Jump(String),
        }
        let mut action: Option<CatalogAction> = None;
        let selected_catalog = &self.config_selected_catalog;
        let description_width = (self.page_width * 0.46).clamp(260.0, 980.0);
        vscroll_min("config_catalog", 240.0, self.page_list_height(300.0)).show_rows(
            ui,
            28.0,
            entries.len(),
            |ui, range| {
                for entry in &entries[range] {
                    let lower = entry.key.to_ascii_lowercase();
                    let present = active_counts.get(&lower).copied().unwrap_or(0);
                    let commented = commented_keys.contains(&lower);
                    let fill = if present > 0 {
                        egui::Color32::from_rgba_unmultiplied(255, 60, 60, 30)
                    } else if commented {
                        egui::Color32::from_rgba_unmultiplied(249, 226, 175, 24)
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    filled_frame(fill, 4.0, (4, 2)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let key_color = if present > 0 {
                                CFG_RED
                            } else if commented {
                                WARNING
                            } else {
                                TEXT
                            };
                            if ui
                                .selectable_label(
                                    selected_catalog.as_deref() == Some(entry.key.as_ref()),
                                    egui::RichText::new(entry.key.as_ref()).color(key_color),
                                )
                                .clicked()
                            {
                                action =
                                    Some(CatalogAction::Details(entry.key.clone().into_owned()));
                            }
                            cfg_badge(ui, entry.category.as_ref(), MUTED);
                            cfg_badge(ui, entry.kind, SUCCESS);
                            ui.add_sized(
                                [description_width, 18.0],
                                egui::Label::new(
                                    egui::RichText::new(entry.description.as_ref())
                                        .color(MUTED)
                                        .size(12.0),
                                )
                                .truncate(),
                            )
                            .on_hover_text(entry.description.as_ref());
                            if present > 0 {
                                cfg_badge(
                                    ui,
                                    if present > 1 {
                                        "in file · duplicate"
                                    } else {
                                        "in file"
                                    },
                                    CFG_RED,
                                );
                                if ui.small_button("Jump").clicked() {
                                    action =
                                        Some(CatalogAction::Jump(entry.key.clone().into_owned()));
                                }
                            } else if commented {
                                cfg_badge(ui, "commented", WARNING);
                                if ui.small_button("Jump").clicked() {
                                    action =
                                        Some(CatalogAction::Jump(entry.key.clone().into_owned()));
                                }
                                if ui.small_button("Add active").clicked() {
                                    action =
                                        Some(CatalogAction::Add(entry.key.clone().into_owned()));
                                }
                            } else if self.config_doc.is_some() {
                                let label = if entry.is_command {
                                    "Add command"
                                } else {
                                    "Add"
                                };
                                if ui.small_button(label).clicked() {
                                    action =
                                        Some(CatalogAction::Add(entry.key.clone().into_owned()));
                                }
                            }
                        });
                    });
                }
            },
        );
        match action {
            Some(CatalogAction::Details(key)) => {
                self.config_selected_catalog = Some(key);
                self.config_selected = None;
            }
            Some(CatalogAction::Add(key)) => self.config_add_catalog_entry(&key),
            Some(CatalogAction::Jump(key)) => self.config_jump_to_key(&key),
            None => {}
        }
    }

    fn config_clear_duplicates(&mut self) {
        if let Some(doc) = &mut self.config_doc {
            let removed = doc.remove_earlier_duplicates();
            self.config_dirty = true;
            self.config_selected = None;
            self.success(format!("Removed {removed} duplicate lines"));
        }
    }

    fn config_clear_merge(&mut self) {
        self.config_merge_decisions.clear();
        self.config_merge_expanded.clear();
    }

    fn config_reset_selection(&mut self) {
        self.config_selected = None;
        self.config_selected_catalog = None;
        self.config_clear_merge();
    }

    /// Apply an edit to the open cfg document; mark dirty and
    /// return true when the edit reports it changed something.
    fn config_edit(&mut self, edit: impl FnOnce(&mut cfg::CfgDocument) -> bool) -> bool {
        let changed = self.config_doc.as_mut().is_some_and(edit);
        self.config_dirty |= changed;
        changed
    }

    fn config_push_line(&mut self, line: cfg::CfgLine) {
        if let Some(doc) = &mut self.config_doc {
            doc.lines.push(line);
            self.config_selected = Some(doc.lines.len() - 1);
            self.config_dirty = true;
        }
    }

    fn open_config(&mut self, path: PathBuf) {
        if self.config_dirty && self.config_path.as_ref() != Some(&path) {
            self.warn(
                "Unsaved cfg changes: save them, or Reload / discard before opening another file."
                    .to_owned(),
            );
            return;
        }
        self.config_doc = Some(cfg::CfgDocument::load(&path));
        self.config_path = Some(path);
        self.config_dirty = false;
        self.config_reset_selection();
    }

    fn save_config(&mut self) {
        let (Some(doc), Some(path)) = (&self.config_doc, &self.config_path) else {
            return;
        };
        match doc.save(path) {
            Ok(()) => {
                self.config_dirty = false;
                self.success(format!("Saved {}", path.display()));
            }
            Err(e) => self.error(format!("Save failed: {e}")),
        }
    }

    fn skin_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_skin"));
        muted_label(ui, "Patch .skin hiding groups (vertex-color alpha): checked groups are hidden when the item is equipped. Input can be a .skin file or a folder of them; output a file or folder.");
        match path_edit_row(
            ui,
            Some("Input:"),
            &mut self.skin.input,
            420.0,
            &[
                ("File…", PathPick::File("Skin", &["skin"])),
                ("Folder…", PathPick::Folder),
            ],
        ) {
            Some(0) => self.skin_inspect(),
            Some(_) => self.skin.current = None,
            None => {}
        }
        path_edit_row(
            ui,
            Some("Output:"),
            &mut self.skin.output,
            420.0,
            &[("Folder…", PathPick::Folder)],
        );
        if let Some(current) = &self.skin.current {
            muted_label(ui, current.as_str());
        }
        ui.add_space(8.0);
        section_label(ui, "Hiding groups");
        ui.horizontal(|ui| {
            for (i, group) in self.skin.groups.iter_mut().enumerate() {
                ui.checkbox(group, format!("{i}"));
            }
        });
        muted_small(
            ui,
            format!(
                "alpha byte: 0x{:02X}",
                modforge_core::skin::groups_to_alpha(self.skin.groups)
            ),
        );
        if primary_button(ui, "Patch").clicked() {
            self.skin_patch();
        }
    }

    fn skin_inspect(&mut self) {
        let path = PathBuf::from(&self.skin.input);
        match std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|data| modforge_core::skin::SkinFile::parse(&data).map_err(|e| e.to_string()))
        {
            Ok(skin) => match skin.hiding_groups() {
                Some(alpha) => {
                    self.skin.groups = modforge_core::skin::alpha_to_groups(alpha);
                    self.skin.current = Some(format!("Current alpha: 0x{alpha:02X}"));
                }
                None => {
                    self.skin.current =
                        Some("No vertex-color chunk — one will be generated".to_owned());
                }
            },
            Err(e) => self.skin.current = Some(format!("Cannot read: {e}")),
        }
    }

    fn skin_patch(&mut self) {
        let input = PathBuf::from(self.skin.input.trim());
        let output = PathBuf::from(self.skin.output.trim());
        if self.skin.input.trim().is_empty() || self.skin.output.trim().is_empty() {
            self.warn("Pick input and output first".to_owned());
            return;
        }
        let alpha = modforge_core::skin::groups_to_alpha(self.skin.groups);
        let patch_one = |src: &PathBuf, dest: &PathBuf| -> Result<(), String> {
            let data = std::fs::read(src).map_err(|e| e.to_string())?;
            let mut skin =
                modforge_core::skin::SkinFile::parse(&data).map_err(|e| e.to_string())?;
            skin.patch_hiding_groups(alpha).map_err(|e| e.to_string())?;
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(dest, skin.to_bytes()).map_err(|e| e.to_string())
        };
        if input.is_dir() {
            let mut files = Vec::new();
            modforge_core::pak::collect_files(&input, &mut files);
            files.retain(|f| {
                f.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("skin"))
            });
            if files.is_empty() {
                self.warn("No .skin files in that folder".to_owned());
                return;
            }
            let (mut ok, mut failed) = (0usize, Vec::new());
            for file in &files {
                let rel = file.strip_prefix(&input).unwrap_or(file);
                match patch_one(file, &output.join(rel)) {
                    Ok(()) => ok += 1,
                    Err(e) => failed.push(format!("{}: {e}", file.display())),
                }
            }
            if failed.is_empty() {
                self.success(format!("Patched {ok} .skin file(s)"));
            } else {
                self.error(format!(
                    "Patched {ok}, failed {}: {}",
                    failed.len(),
                    failed.join("; ")
                ));
            }
        } else {
            let dest = if output.is_dir()
                || !output
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("skin"))
            {
                output.join(input.file_name().unwrap_or_default())
            } else {
                output
            };
            match patch_one(&input, &dest) {
                Ok(()) => self.success(format!("Patched {}", dest.display())),
                Err(e) => self.error(e),
            }
        }
    }

    fn merge_add_sources(&mut self, files: Vec<PathBuf>) {
        for f in files {
            if !self.merge.sources.contains(&f) {
                self.merge.sources.push(f);
            }
        }
        self.merge.plan = None;
        self.merge.choices.clear();
    }

    fn merge_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_merge"));
        muted_label(ui, "Merge several .pak files into one. Identical duplicates merge automatically; entries with different content are conflicts you resolve by picking the winning source.");
        ui.horizontal(|ui| {
            if ui.button("Add paks…").clicked() {
                if let Some(files) = rfd::FileDialog::new()
                    .add_filter("Pak", &["pak", "zip"])
                    .pick_files()
                {
                    self.merge_add_sources(files);
                }
            }
            if ui.button("Add folder…").clicked() {
                if let Some(dir) = pick_folder() {
                    let mut files = Vec::new();
                    modforge_core::pak::collect_files(&dir, &mut files);
                    files.retain(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak")));
                    files.sort();
                    self.merge_add_sources(files);
                }
            }
            if ui.button("Clear").clicked() {
                self.merge = MergeState::default();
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
        }
        if self.merge.sources.len() >= 2 && ui.button("Analyze").clicked() {
            match modforge_core::pak::plan_merge(&self.merge.sources) {
                Ok(plan) => {
                    self.merge.choices.clear();
                    self.merge.identical = plan.identical_duplicates();
                    self.merge.plan = Some(plan);
                }
                Err(e) => self.error(e.to_string()),
            }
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
            self.merge.identical,
            conflicts.len()
        ));
        if !conflicts.is_empty() {
            ui.label(
                egui::RichText::new("Resolve conflicts — pick the winning source:")
                    .strong()
                    .color(WARNING),
            );
            vscroll("conflict_keys", self.page_list_height(320.0)).show(ui, |ui| {
                for key in &conflicts {
                    let display = plan.display_names.get(*key).unwrap_or(key);
                    ui.monospace(display.as_str());
                    ui.horizontal_wrapped(|ui| {
                        for candidate in &plan.entries[*key] {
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
                                match self.merge.choices.get_mut(key.as_str()) {
                                    Some(choice) => *choice = candidate.source,
                                    None => {
                                        self.merge.choices.insert((*key).clone(), candidate.source);
                                    }
                                }
                            }
                        }
                    });
                }
            });
        }
        let unresolved = conflicts
            .iter()
            .filter(|k| !self.merge.choices.contains_key(k.as_str()))
            .count();
        ui.horizontal(|ui| {
            ui.label("Output:");
            ui.add(egui::TextEdit::singleline(&mut self.merge.output).desired_width(380.0));
            if ui.button("Save as…").clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("Pak", &["pak"])
                    .set_file_name("merged.pak")
                    .save_file()
                {
                    self.merge.output = f.display().to_string();
                }
            }
        });
        let can_merge = unresolved == 0 && !self.merge.output.trim().is_empty();
        if ui
            .add_enabled(can_merge, egui::Button::new("Merge"))
            .clicked()
        {
            let dest = PathBuf::from(self.merge.output.trim());
            match modforge_core::pak::execute_merge(&plan, &self.merge.choices, &dest) {
                Ok(report) => self.success(format!(
                    "Merged {} entries ({} conflicts resolved) into {}",
                    report.entries,
                    report.conflicts_resolved,
                    dest.display()
                )),
                Err(e) => self.error(e.to_string()),
            }
        } else if unresolved > 0 {
            ui.label(
                egui::RichText::new(format!("{unresolved} conflict(s) still unresolved"))
                    .color(WARNING),
            );
        }
        self.merge.plan = Some(plan);
    }

    fn scripts_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_scripts"));
        if self.scripts.source == ScriptsSource::Unchosen {
            self.scripts.source = ScriptsSource::from_mod_index(self.edit_mod);
            self.scripts_reload();
        }
        let mut selector = self.scripts.source.mod_index();
        ui.horizontal(|ui| {
            ui.label(self.t("ui_mod"));
            self.mod_selector(ui, "scripts_mod", &mut selector, true);
            ui.label(self.t("ui_type"));
            egui::ComboBox::from_id_salt("scripts_type")
                .selected_text(match self.scripts.tab {
                    ScriptsTab::Scripts => "Lua (.lua)",
                    ScriptsTab::Entities => "Entities (.ent)",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.scripts.tab, ScriptsTab::Scripts, "Lua (.lua)");
                    ui.selectable_value(
                        &mut self.scripts.tab,
                        ScriptsTab::Entities,
                        "Entities (.ent)",
                    );
                });
            let hint = match self.scripts.tab {
                ScriptsTab::Scripts => "filter scripts",
                ScriptsTab::Entities => "filter entities",
            };
            search_field(
                ui,
                &mut self.scripts.search,
                hint,
                260.0,
                Some("scripts_search"),
            );
            if ui.button("Reload").clicked() {
                if self.scripts.dirty {
                    self.confirm_discard(crate::app::PendingDiscard::ReloadScripts);
                } else {
                    self.scripts_reload();
                }
            }
            if self.scripts.tab == ScriptsTab::Scripts && selector.is_some() {
                ui.separator();
                if ui.button("New entry point").clicked() {
                    self.scripts_new_entry();
                }
            }
        });
        ui.add_space(8.0);
        if selector != self.scripts.source.mod_index() {
            if self.scripts.dirty {
                // Not applying the selector reverts the combo next
                // frame; confirm runs the switch for real.
                self.confirm_discard(crate::app::PendingDiscard::SwitchScriptsSource(selector));
            } else {
                self.scripts.source = ScriptsSource::from_mod_index(selector);
                self.scripts_reload();
            }
        }
        let is_base = self.scripts.source == ScriptsSource::BaseGame;
        {
            let Some(forge) = self.forge.as_ref() else {
                return;
            };
            match self
                .scripts
                .source
                .mod_index()
                .and_then(|i| forge.mods.get(i))
            {
                Some(m) => {
                    if self.scripts.mod_id != m.id {
                        self.scripts.mod_id.clone_from(&m.id);
                    }
                }
                None if is_base => self.scripts.mod_id.clear(),
                None => return,
            }
        }
        let mod_id = std::mem::take(&mut self.scripts.mod_id);
        if self.scripts.tab == ScriptsTab::Entities {
            self.entities_section(ui, &mod_id);
            self.scripts.mod_id = mod_id;
            return;
        }
        if !is_base && self.scripts.entry_index.is_none() {
            ui.label(
                egui::RichText::new(format!(
                    "No entry point Scripts/Mods/{mod_id}.lua — Lua code will not run"
                ))
                .color(WARNING),
            );
        }
        if !self.scripts.missing_refs.is_empty() {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!(
                        "LoadScript targets not in this {}: {}",
                        if is_base { "game data" } else { "mod" },
                        self.scripts.missing_refs_joined
                    ))
                    .color(WARNING),
                )
                .wrap(),
            );
        }
        ui.add_space(6.0);
        // Virtualized list over cached filtered indices: base game
        // is 26k scripts, laying out every row per frame (the old
        // code) made this tab slower than Localization.
        self.ensure_scripts_filtered();
        let filtered = self
            .scripts
            .filtered_cache
            .take()
            .map(|(_, indices)| indices)
            .unwrap_or_default();
        let mut open: Option<usize> = None;
        ui.horizontal_top(|ui| {
            // Left picker column with a bounded width, like the items
            // page: long .pak paths used to expand the scroll area
            // and push the editor off-screen (horizontal page scroll).
            let list_width = (ui.available_width() * 0.42).max(280.0);
            let label_chars = ((list_width / 7.0) as usize).clamp(24, 80);
            ui.vertical(|ui| {
                ui.set_width(list_width);
                if self.scripts.scripts.is_empty() {
                    muted_label(ui, "No .lua scripts in this mod");
                }
                vscroll_min("scripts_list", 320.0, self.page_list_height(190.0)).show_rows(
                    ui,
                    22.0,
                    filtered.len(),
                    |ui, range| {
                        for &i in &filtered[range] {
                            let script = &self.scripts.scripts[i];
                            let tag = if self.scripts.entry_index == Some(i) {
                                " ★"
                            } else if script.loose.is_none() {
                                " (pak)"
                            } else {
                                ""
                            };
                            let selected = self.scripts.selected == Some(i);
                            let full = format!("{}{tag}", script.inner);
                            let label = truncate_ellipsis(full.clone(), label_chars, label_chars);
                            if ui
                                .selectable_label(selected, label)
                                .on_hover_text(full)
                                .clicked()
                            {
                                open = Some(i);
                            }
                        }
                    },
                );
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                if let Some(selected) = self.scripts.selected {
                    if let Some(script) = self.scripts.scripts.get(selected) {
                        let full = format!(
                            "{}{}",
                            script.inner,
                            if self.scripts.dirty {
                                "  (unsaved)"
                            } else {
                                ""
                            }
                        );
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(truncate_ellipsis(full.clone(), 110, 109))
                                    .monospace()
                                    .color(MUTED),
                            )
                            .truncate(),
                        )
                        .on_hover_text(full);
                    }
                }
                self.scripts_editor(ui);
                for problem in self.scripts_syntax_problems() {
                    ui.colored_label(DANGER, problem);
                }
                ui.horizontal(|ui| {
                    if is_base {
                        muted_label(
                            ui,
                            "Base game scripts are read-only — copy one into a mod to change it",
                        );
                    } else if primary_button(ui, "Save").clicked() {
                        self.scripts_save(&mod_id);
                    }
                });
            });
        });
        // Restore the filtered cache unless a reload cleared it
        // (and the search text still matches what it was built for).
        if self.scripts.filtered_cache.is_none() {
            self.scripts.filtered_cache = Some((self.scripts.search.clone(), filtered));
        }
        self.scripts.mod_id = mod_id;
        if let Some(i) = open {
            self.scripts_open(i);
        }
    }

    /// Current autocomplete candidates, honouring Esc dismissal and
    /// resetting the selection when the typed prefix changes.
    fn scripts_completions(&mut self) -> Option<modforge_core::lua::Completions> {
        let cursor = self.scripts.editor_cursor?;
        let comp = modforge_core::lua::completions(&self.scripts.text, cursor)?;
        if self
            .scripts
            .completion_dismissed
            .as_ref()
            .is_some_and(|(c, p)| *c == cursor && *p == comp.prefix)
        {
            return None;
        }
        if comp.prefix != self.scripts.completion_prefix {
            self.scripts.completion_prefix.clone_from(&comp.prefix);
            self.scripts.completion_selected = 0;
        }
        self.scripts.completion_selected = self
            .scripts
            .completion_selected
            .min(comp.items.len().saturating_sub(1));
        Some(comp)
    }

    /// The Lua code editor with API autocomplete popup. Keys are consumed
    /// before the TextEdit sees them while the popup is open, so Tab/Enter
    /// accept instead of indenting/newline and arrows move the selection
    /// instead of the cursor. The GUI cannot be screenshot-verified in
    /// the sandbox; this needs nukuhack's eyes on a real machine.
    fn scripts_editor(&mut self, ui: &mut egui::Ui) {
        let mut accept: Option<usize> = None;
        if self.scripts.editor_focused {
            if let Some(comp) = self.scripts_completions() {
                let count = comp.items.len();
                let (down, up, esc, tab, enter) = ui.input_mut(|i| {
                    (
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                    )
                });
                if down {
                    self.scripts.completion_selected =
                        (self.scripts.completion_selected + 1) % count;
                }
                if up {
                    self.scripts.completion_selected =
                        (self.scripts.completion_selected + count - 1) % count;
                }
                if esc {
                    if let Some(cursor) = self.scripts.editor_cursor {
                        self.scripts.completion_dismissed = Some((cursor, comp.prefix));
                    }
                }
                if tab || enter {
                    accept = Some(self.scripts.completion_selected);
                }
            }
        }

        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
            let mut job = lua_highlight(text.as_str());
            job.wrap.max_width = wrap_width;
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let mut output = egui::TextEdit::multiline(&mut self.scripts.text)
            .code_editor()
            .desired_width(ui.available_width())
            .desired_rows(28)
            .layouter(&mut layouter)
            .show(ui);
        if output.response.changed() {
            self.scripts.dirty = true;
        }
        self.scripts.editor_focused = output.response.has_focus();
        let cursor_char = output.cursor_range.map(|r| r.primary.index.0);
        self.scripts.editor_cursor = cursor_char.map(|c| char_to_byte(&self.scripts.text, c));

        if accept.is_none() && self.scripts.editor_focused {
            if let (Some(comp), Some(cursor_char)) = (self.scripts_completions(), cursor_char) {
                accept = self.scripts_completion_popup(ui, &output, &comp, cursor_char);
            }
        }

        if let Some(index) = accept {
            if let (Some(cursor), Some(comp)) =
                (self.scripts.editor_cursor, self.scripts_completions())
            {
                if let Some(item) = comp.items.get(index) {
                    let new_cursor = modforge_core::lua::apply_completion(
                        &mut self.scripts.text,
                        cursor,
                        &comp,
                        item,
                    );
                    self.scripts.dirty = true;
                    self.scripts.editor_cursor = Some(new_cursor);
                    self.scripts.completion_dismissed = None;
                    let char_index = byte_to_char(&self.scripts.text, new_cursor);
                    let range = egui::text::CCursorRange::one(egui::text::CCursor::new(char_index));
                    output.state.cursor.set_char_range(Some(range));
                    output.state.store(ui.ctx(), output.response.id);
                    ui.ctx().request_repaint();
                }
            }
        }
        ui.label(
            egui::RichText::new(
                "Autocomplete: type a name or System. — ↑↓ select, Tab/Enter accept, Esc dismiss",
            )
            .color(MUTED)
            .size(11.0),
        );
    }

    /// Draw the completion popup under the cursor; returns the clicked
    /// item index, if any.
    fn scripts_completion_popup(
        &mut self,
        ui: &egui::Ui,
        output: &egui::text_edit::TextEditOutput,
        comp: &modforge_core::lua::Completions,
        cursor_char: usize,
    ) -> Option<usize> {
        let cursor_rect = output
            .galley
            .pos_from_cursor(egui::text::CCursor::new(cursor_char));
        let mut pos = output.galley_pos + cursor_rect.left_bottom().to_vec2();
        let screen = ui.ctx().content_rect();
        pos.x = pos.x.min(screen.right() - 460.0).max(screen.left());
        if pos.y + 340.0 > screen.bottom() {
            pos.y = (output.galley_pos.y + cursor_rect.top() - 340.0).max(screen.top());
        }
        let selected = self.scripts.completion_selected;
        let start = selected
            .saturating_sub(5)
            .min(comp.items.len().saturating_sub(12));
        let mut hovered: Option<usize> = None;
        let mut clicked: Option<usize> = None;
        egui::Area::new(egui::Id::unique("lua_completion_popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(440.0);
                    for (i, item) in comp.items.iter().enumerate().skip(start).take(12) {
                        let label =
                            truncate_ellipsis(format!("{}  {}", item.insert, item.detail), 64, 63);
                        let resp = ui.selectable_label(
                            i == selected,
                            egui::RichText::new(label).monospace().size(12.5),
                        );
                        if resp.hovered() {
                            hovered = Some(i);
                        }
                        if resp.clicked() {
                            clicked = Some(i);
                        }
                    }
                    if let Some(item) = comp.items.get(selected) {
                        if !item.summary.is_empty() {
                            ui.separator();
                            muted_small(ui, &item.summary);
                        }
                    }
                });
            });
        if let Some(i) = hovered {
            self.scripts.completion_selected = i;
        }
        clicked
    }

    /// Entities (.ent) tab: list, edit, create, and jump to the Lua.
    /// A script path that does not exist yet is a warning with a
    /// "Create script" button, never a rejection — the .ent can be
    /// made first and the Lua second, with made-up names throughout.
    fn entities_section(&mut self, ui: &mut egui::Ui, mod_id: &str) {
        use modforge_core::entities::{default_script_path, normalize_script_path};
        self.ensure_entities_loaded();
        let read_only = mod_id.is_empty();
        muted_label(
            ui,
            "Entity classes: Data/Entities/<Name>.ent points at a Lua class script. \
                 Names and script paths can be made up — create the .ent first, the script after.",
        );
        ui.add_space(6.0);
        // Take the list instead of cloning every entity per frame;
        // restored at the end. Known-script set is reload-cached and
        // borrowed plainly via disjoint field borrows below.
        let entities = std::mem::take(&mut self.scripts.entities);
        let list_height = self.page_list_height(190.0);
        let ScriptsState {
            known_scripts: known,
            entity_selected,
            entity_name,
            entity_script,
            entity_invisible,
            new_entity_name,
            new_entity_script,
            search,
            ..
        } = &mut self.scripts;
        // Search filters entities by name/inner path, like scripts.
        // Indices into `entities`, so selection/actions keep using
        // the real position.
        let filtered: Vec<usize> = if search.is_empty() {
            (0..entities.len()).collect()
        } else {
            entities
                .iter()
                .enumerate()
                .filter(|(_, ent)| {
                    modforge_core::util::contains_ignore_case(&ent.name, search)
                        || modforge_core::util::contains_ignore_case(&ent.inner, search)
                })
                .map(|(i, _)| i)
                .collect()
        };
        let known: &std::collections::HashSet<String> = known;
        let mut select: Option<usize> = None;
        let mut save = false;
        let mut create = false;
        let mut open_script = false;
        let mut create_script = false;
        let mut pick_for_edit = false;
        let mut pick_for_new = false;
        ui.horizontal_top(|ui| {
            // Bounded left picker column, same as scripts/items:
            // long names must not push the detail column off-screen.
            let list_width = (ui.available_width() * 0.42).max(280.0);
            let label_chars = ((list_width / 7.0) as usize).clamp(24, 80);
            ui.vertical(|ui| {
                ui.set_width(list_width);
                if entities.is_empty() {
                    muted_label(ui, "No .ent entities in this mod yet");
                }
                vscroll_min("entities_list", 320.0, list_height).show_rows(
                    ui,
                    22.0,
                    filtered.len(),
                    |ui, range| {
                        for &i in &filtered[range] {
                            let ent = &entities[i];
                            let tag = match &ent.script {
                                None => " (no script)",
                                Some(script) if !known.contains(&script.to_lowercase()) => {
                                    " (script missing)"
                                }
                                Some(_) if ent.loose.is_none() => " (pak)",
                                Some(_) => "",
                            };
                            let selected = *entity_selected == Some(i);
                            let full = format!("{}{tag}", ent.name);
                            let label = truncate_ellipsis(full.clone(), label_chars, label_chars);
                            if ui
                                .selectable_label(selected, label)
                                .on_hover_text(format!("{}\n{}", ent.inner, full))
                                .clicked()
                            {
                                select = Some(i);
                            }
                        }
                    },
                );
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                if let Some(ent) = entity_selected.and_then(|i| entities.get(i)) {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(truncate_ellipsis(ent.inner.clone(), 110, 109))
                                .monospace()
                                .color(MUTED),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&ent.inner);
                    pick_for_edit = entity_form(
                        ui,
                        entity_name,
                        "",
                        entity_script,
                        "Scripts/Entities/MyThing.lua (made-up is fine)",
                        !read_only,
                    );
                    ui.checkbox(entity_invisible, "Invisible (editor helper)");
                    for (attr, value) in &ent.extra_attrs {
                        muted_small(ui, format!("{attr}=\"{value}\" (preserved)"));
                    }
                    let script = normalize_script_path(entity_script);
                    match &script {
                        None => {
                            muted_label(ui, "No script — valid for area/volume-style entities.");
                        }
                        Some(script) if known.contains(&script.to_lowercase()) => {
                            ui.colored_label(SUCCESS, "Script is in this mod.");
                        }
                        Some(_) => {
                            ui.label(
                                egui::RichText::new(
                                    "Script not in this mod yet — save the .ent anyway, \
                                     or create the script now.",
                                )
                                .color(WARNING),
                            );
                        }
                    }
                    ui.horizontal(|ui| {
                        if read_only {
                            muted_label(ui, "Base game entities are read-only");
                        } else if primary_button(ui, "Save .ent").clicked() {
                            save = true;
                        }
                        if let Some(script) = &script {
                            if known.contains(&script.to_lowercase()) {
                                if ui.button("Open script").clicked() {
                                    open_script = true;
                                }
                            } else if !read_only && ui.button("Create script").clicked() {
                                create_script = true;
                            }
                        }
                    });
                    ui.add_space(10.0);
                    ui.separator();
                }
                if read_only {
                    return;
                }
                ui.label(egui::RichText::new("New entity").strong().color(TEXT));
                let hint: std::borrow::Cow<'_, str> = if new_entity_name.trim().is_empty() {
                    "Scripts/Entities/MyThing.lua".into()
                } else {
                    default_script_path(new_entity_name.trim()).into()
                };
                pick_for_new = entity_form(
                    ui,
                    new_entity_name,
                    "MyThing",
                    new_entity_script,
                    &hint,
                    true,
                );
                muted_small(
                    ui,
                    "Leave Script empty for the default path. The file does not \
                         need to exist yet.",
                );
                if primary_button(ui, "Create .ent").clicked() {
                    create = true;
                }
            });
        });
        self.scripts.entities = entities;
        if let Some(i) = select {
            self.scripts.entity_selected = Some(i);
            if let Some(ent) = self.scripts.entities.get(i) {
                self.scripts.entity_name.clone_from(&ent.name);
                match &ent.script {
                    Some(script) => self.scripts.entity_script.clone_from(script),
                    None => self.scripts.entity_script.clear(),
                }
                self.scripts.entity_invisible = ent.invisible;
            }
        }
        if pick_for_edit {
            if let Some(path) = self.pick_lua_script(mod_id) {
                self.scripts.entity_script = path;
            }
        }
        if pick_for_new {
            if let Some(path) = self.pick_lua_script(mod_id) {
                self.scripts.new_entity_script = path;
            }
        }
        if save {
            self.entity_save(mod_id);
        }
        if create {
            self.entity_create(mod_id);
        }
        if open_script {
            if let Some(script) = normalize_script_path(&self.scripts.entity_script) {
                if !self.scripts_open_inner(&script) {
                    self.warn(format!("{script} is not in this mod"));
                }
            }
        }
        if create_script {
            self.entity_create_script(mod_id);
        }
    }

    /// Optional file picker to connect an existing .lua: a file inside
    /// the mod's Data folder becomes its inner path; a file elsewhere
    /// becomes `Scripts/Entities/<file name>` (copy/create it there).
    fn pick_lua_script(&mut self, mod_id: &str) -> Option<String> {
        let forge = self.forge();
        let data = mod_folder(&forge.user_config.game_dir, mod_id).join("Data");
        let start = data.join("Scripts");
        let mut dialog = rfd::FileDialog::new()
            .set_title("Pick entity Lua script")
            .add_filter("Lua scripts", &["lua"]);
        if start.is_dir() {
            dialog = dialog.set_directory(&start);
        } else if data.is_dir() {
            dialog = dialog.set_directory(&data);
        }
        let picked = dialog.pick_file()?;
        if let Ok(rel) = picked.strip_prefix(&data) {
            return modforge_core::entities::normalize_script_path(&rel.to_string_lossy());
        }
        let file_name = picked.file_name()?.to_string_lossy();
        self.warn(format!(
            "Picked file is outside the mod's Data folder — using \
             Scripts/Entities/{file_name}; copy it there or use Create script"
        ));
        modforge_core::entities::normalize_script_path(&format!("Scripts/Entities/{file_name}"))
    }

    fn entity_save(&mut self, mod_id: &str) {
        if self.scripts.dirty {
            self.warn(
                "Unsaved script changes: save the script before entity changes reload it."
                    .to_owned(),
            );
            return;
        }
        use modforge_core::entities::{entity_name_valid, normalize_script_path};
        let Some(selected) = self.scripts.entity_selected else {
            return;
        };
        let Some(mut ent) = self.scripts.entities.get(selected).cloned() else {
            return;
        };
        let name = self.scripts.entity_name.trim().to_owned();
        if !entity_name_valid(&name) {
            self.warn("Entity name is empty or contains path characters".to_owned());
            return;
        }
        ent.name = name;
        ent.script = if self.scripts.entity_script.trim().is_empty() {
            None
        } else {
            let Some(script) = normalize_script_path(&self.scripts.entity_script) else {
                self.warn("Script path escapes the mod (\"..\") — not saved".to_owned());
                return;
            };
            Some(script)
        };
        ent.invisible = self.scripts.entity_invisible;
        let forge = self.forge();
        // loose .ent saves in place; pak .ent becomes a loose override
        let fallback;
        let dest: &std::path::Path = if let Some(p) = &ent.loose {
            p
        } else {
            fallback = mod_folder(&forge.user_config.game_dir, mod_id)
                .join("Data")
                .join(&ent.inner);
            &fallback
        };
        if self.write_file_toast(dest, ent.render(), format!("Saved {}", dest.display())) {
            let inner = ent.inner;
            self.scripts_reload();
            self.entity_reselect(&inner);
        }
    }

    fn entity_create(&mut self, mod_id: &str) {
        if self.scripts.dirty {
            self.warn(
                "Unsaved script changes: save the script before entity changes reload it."
                    .to_owned(),
            );
            return;
        }
        use modforge_core::entities::{
            default_script_path, entity_name_valid, normalize_script_path, EntityDef,
        };
        let name = self.scripts.new_entity_name.trim().to_owned();
        if !entity_name_valid(&name) {
            self.warn("Give the entity a name without path characters".to_owned());
            return;
        }
        let script_input: std::borrow::Cow<'_, str> =
            if self.scripts.new_entity_script.trim().is_empty() {
                default_script_path(&name).into()
            } else {
                self.scripts.new_entity_script.as_str().into()
            };
        let Some(script) = normalize_script_path(&script_input) else {
            self.warn("Script path escapes the mod (\"..\") — not created".to_owned());
            return;
        };
        let forge = self.forge();
        let dest = mod_folder(&forge.user_config.game_dir, mod_id)
            .join("Data/Entities")
            .join(format!("{name}.ent"));
        if dest.exists() {
            self.warn(format!("{} already exists", dest.display()));
            return;
        }
        let msg = format!(
            "Created {} — script does not need to exist yet",
            dest.display()
        );
        let ent = EntityDef {
            inner: format!("Entities/{name}.ent"),
            loose: Some(dest.clone()),
            pak: None,
            name,
            script: Some(script),
            invisible: false,
            extra_attrs: Vec::new(),
        };
        if self.write_file_toast(&dest, ent.render(), msg) {
            self.scripts.new_entity_name.clear();
            self.scripts.new_entity_script.clear();
            let inner = ent.inner;
            self.scripts_reload();
            self.scripts.tab = ScriptsTab::Entities;
            self.entity_reselect(&inner);
        }
    }

    /// Create the selected entity's Lua from the entity template and
    /// open it in the script editor immediately.
    fn entity_create_script(&mut self, mod_id: &str) {
        if self.scripts.dirty {
            self.warn(
                "Unsaved script changes: save the script before creating another.".to_owned(),
            );
            return;
        }
        use modforge_core::entities::{entity_script_template, normalize_script_path};
        let Some(script) = normalize_script_path(&self.scripts.entity_script) else {
            self.warn("No script path to create".to_owned());
            return;
        };
        let forge = self.forge();
        let dest = mod_folder(&forge.user_config.game_dir, mod_id)
            .join("Data")
            .join(&script);
        if dest.exists() {
            self.warn(format!("{} already exists", dest.display()));
            return;
        }
        let template = entity_script_template(self.scripts.entity_name.trim());
        if self.write_file_toast(&dest, template, format!("Created {}", dest.display())) {
            // reload scripts but stay able to open the new file;
            // scripts_reload clears selections, so reopen by path
            let entity_inner = self
                .scripts
                .entity_selected
                .and_then(|i| self.scripts.entities.get(i))
                .map(|e| e.inner.clone());
            self.scripts_reload();
            if let Some(inner) = entity_inner {
                self.entity_reselect(&inner);
            }
            if !self.scripts_open_inner(&script) {
                self.warn(format!("Created {script} but could not open it"));
            }
        }
    }

    fn entity_reselect(&mut self, inner: &str) {
        self.ensure_entities_loaded();
        self.scripts.entity_selected = self
            .scripts
            .entities
            .iter()
            .position(|e| e.inner.eq_ignore_ascii_case(inner));
        if let Some(ent) = self
            .scripts
            .entity_selected
            .and_then(|i| self.scripts.entities.get(i))
        {
            self.scripts.entity_name.clone_from(&ent.name);
            match &ent.script {
                Some(script) => self.scripts.entity_script.clone_from(script),
                None => self.scripts.entity_script.clear(),
            }
            self.scripts.entity_invisible = ent.invisible;
        }
    }

    /// Folder the current scripts source collects from (mod folder,
    /// or the game dir for base game — same shape, `Data/` inside).
    fn scripts_folder(&self) -> Option<PathBuf> {
        let forge = self.forge.as_ref()?;
        match self.scripts.source.mod_index() {
            Some(index) => {
                let m = forge.mods.get(index)?;
                Some(mod_folder(&forge.user_config.game_dir, &m.id))
            }
            None => Some(PathBuf::from(&forge.user_config.game_dir)),
        }
    }

    pub(crate) fn scripts_reload(&mut self) {
        let Some(folder) = self.scripts_folder() else {
            return;
        };
        self.scripts.scripts = modforge_core::lua::collect_scripts(&folder);
        self.scripts.selected = None;
        self.scripts.text.clear();
        self.scripts.dirty = false;
        self.scripts.editor_cursor = None;
        self.scripts.completion_dismissed = None;
        self.scripts.filtered_cache = None;
        self.scripts.syntax_cache = None;
        // Entities are lazy: only collected when the Entities tab
        // is actually shown (or a reselect needs them).
        self.scripts.entities.clear();
        self.scripts.entities_loaded = false;
        self.scripts.entity_selected = None;
        // Entry point index, once (was a 26k scan per frame).
        self.scripts.entry_index = self
            .scripts
            .source
            .mod_index()
            .and_then(|i| self.forge.as_ref()?.mods.get(i))
            .and_then(|m| {
                self.scripts
                    .scripts
                    .iter()
                    .position(|s| s.is_entry_point(&m.id))
            });
        let known: std::collections::HashSet<String> = self
            .scripts
            .scripts
            .iter()
            .map(|s| s.inner.to_lowercase())
            .collect();
        // Bulk parallel pak read in core (was one pak reopen +
        // central-directory scan per script: 26k opens for base).
        self.scripts.missing_refs =
            modforge_core::lua::missing_load_script_refs(&self.scripts.scripts, &known);
        self.scripts.missing_refs_joined = self.scripts.missing_refs.join(", ");
        self.scripts.known_scripts = known;
    }

    /// Collect entities on first need after a reload.
    fn ensure_entities_loaded(&mut self) {
        if self.scripts.entities_loaded {
            return;
        }
        self.scripts.entities_loaded = true;
        if let Some(folder) = self.scripts_folder() {
            self.scripts.entities = modforge_core::entities::collect_entities(&folder);
        }
    }

    /// Filtered script indices for the current search text, cached
    /// (filtering 26k paths per frame was the other half of the
    /// list lag; the rows themselves are virtualized).
    fn ensure_scripts_filtered(&mut self) {
        let fresh = self
            .scripts
            .filtered_cache
            .as_ref()
            .is_some_and(|(search, _)| search == &self.scripts.search);
        if fresh {
            return;
        }
        let needle = &self.scripts.search;
        let indices: Vec<usize> = self
            .scripts
            .scripts
            .iter()
            .enumerate()
            .filter(|(_, script)| {
                needle.is_empty()
                    || modforge_core::util::contains_ignore_case(&script.inner, needle)
            })
            .map(|(i, _)| i)
            .collect();
        self.scripts.filtered_cache = Some((self.scripts.search.clone(), indices));
    }

    /// Syntax problems for the editor text, cached by hash+len so
    /// an unchanged buffer is not rescanned every frame.
    fn scripts_syntax_problems(&mut self) -> Vec<String> {
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.scripts.text.hash(&mut hasher);
        let key = (hasher.finish(), self.scripts.text.len());
        if let Some((hash, len, problems)) = &self.scripts.syntax_cache {
            if (*hash, *len) == key {
                return problems.clone();
            }
        }
        let problems = modforge_core::lua::syntax_problems(&self.scripts.text);
        self.scripts.syntax_cache = Some((key.0, key.1, problems.clone()));
        problems
    }

    /// Open a script in the editor by index into `scripts.scripts`.
    pub(crate) fn scripts_open(&mut self, index: usize) {
        if self.scripts.dirty && self.scripts.selected != Some(index) {
            self.confirm_discard(crate::app::PendingDiscard::OpenScript(index));
            return;
        }
        let Some(result) = self.scripts.scripts.get(index).map(|s| s.read()) else {
            return;
        };
        self.scripts.selected = Some(index);
        self.scripts.tab = ScriptsTab::Scripts;
        match result {
            Ok(text) => {
                self.scripts.text = text;
                self.scripts.dirty = false;
                self.scripts.editor_cursor = None;
                self.scripts.completion_dismissed = None;
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    /// Open the script at an inner path (e.g. from an .ent) in the
    /// editor. Returns false when the mod has no such script yet.
    fn scripts_open_inner(&mut self, inner: &str) -> bool {
        if let Some(i) = self
            .scripts
            .scripts
            .iter()
            .position(|s| s.inner.eq_ignore_ascii_case(inner))
        {
            self.scripts_open(i);
            true
        } else {
            false
        }
    }

    fn scripts_new_entry(&mut self) {
        if self.scripts.dirty {
            self.warn(
                "Unsaved script changes: save the script before creating the entry point."
                    .to_owned(),
            );
            return;
        }
        let Some(index) = self.scripts.source.mod_index() else {
            return;
        };
        let forge = self.forge();
        let Some(m) = forge.mods.get(index) else {
            return;
        };
        let path = mod_folder(&forge.user_config.game_dir, &m.id)
            .join("Data/Scripts/Mods")
            .join(format!("{}.lua", m.id));
        if path.exists() {
            self.warn("Entry point already exists".to_owned());
            return;
        }
        let template = modforge_core::lua::entry_point_template(&m.id, &m.name);
        if self.write_file_toast(&path, template, format!("Created {}", path.display())) {
            self.scripts_reload();
        }
    }

    fn scripts_save(&mut self, mod_id: &str) {
        let Some(selected) = self.scripts.selected else {
            return;
        };
        let Some(script) = self.scripts.scripts.get(selected) else {
            return;
        };
        let was_pak = script.loose.is_none();
        let forge = self.forge();
        // loose scripts save in place; pak scripts become a loose override
        // under Data/ (export packs it into data.pak, which wins by path)
        let fallback;
        let dest: &std::path::Path = if let Some(p) = &script.loose {
            p
        } else {
            fallback = mod_folder(&forge.user_config.game_dir, mod_id)
                .join("Data")
                .join(&script.inner);
            &fallback
        };
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(dest, &self.scripts.text) {
            Ok(()) => {
                self.scripts.dirty = false;
                self.success(format!("Saved {}", dest.display()));
                if was_pak {
                    self.scripts_reload();
                }
            }
            Err(e) => self.error(e.to_string()),
        }
    }
}

fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}

fn byte_to_char(text: &str, byte_index: usize) -> usize {
    text[..byte_index.min(text.len())].chars().count()
}

/// Minimal Lua syntax highlighting for the script editor.
fn lua_highlight(source: &str) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    const KEYWORDS: &[&str] = &[
        "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if",
        "in", "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
    ];
    let font = egui::FontId::monospace(13.0);
    let mut job = LayoutJob::default();
    let bytes = source.as_bytes();
    let mut i = 0;
    let mut start = 0;
    let push = |job: &mut LayoutJob, text: &str, color: egui::Color32| {
        if !text.is_empty() {
            job.append(text, 0.0, TextFormat::simple(font.clone(), color));
        }
    };
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'-' && bytes.get(i + 1) == Some(&b'-') {
            push(&mut job, &source[start..i], TEXT);
            let end = source[i..].find('\n').map_or(source.len(), |n| i + n);
            push(&mut job, &source[i..end], MUTED);
            i = end;
            start = i;
        } else if c == b'"' || c == b'\'' {
            push(&mut job, &source[start..i], TEXT);
            let mut end = i + 1;
            while end < bytes.len() && bytes[end] != c && bytes[end] != b'\n' {
                if bytes[end] == b'\\' {
                    end += 1;
                }
                end += 1;
            }
            let end = (end + 1).min(source.len());
            push(&mut job, &source[i..end], SUCCESS);
            i = end;
            start = i;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let mut end = i;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            if KEYWORDS.contains(&&source[i..end]) {
                push(&mut job, &source[start..i], TEXT);
                push(&mut job, &source[i..end], ACCENT);
                start = end;
            }
            i = end;
        } else {
            i += 1;
        }
    }
    push(&mut job, &source[start..], TEXT);
    job
}
