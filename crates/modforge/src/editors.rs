//! Item, localization and STORM editors.
//!
//! Functionality port of the Swing edit pages, with their known bugs fixed:
//! nested XML edits actually save, invalid UUIDs abort the save instead of
//! toasting success, STORM "Save to Mod" actually saves, language switching
//! does not silently discard edits.

use crate::app::{App, BrowserKind, ConfirmAction, Page, ACCENT, DANGER, MUTED, SUCCESS, WARNING};
use crate::pages::{
    card, danger_button, form_text_toggle, header, icon_small_button, language_selector,
    primary_button, removable_list, section_label, text_buffer_ui, undo_redo_buttons, vscroll_min,
    TextBuffer,
};
use indexmap::IndexMap;
use modforge_core::catalog::field_info;
use modforge_core::data_tables::BUFF_PARAMS;
use modforge_core::error::Error;
use modforge_core::language::Language;
use modforge_core::model::{enum_values, AttrValue, Attribute, BuffParam, ModItem};
use modforge_core::storm::{Storm, StormRule};
use modforge_core::xml::XmlNode;

// ── Item editor ───────────────────────────────────────────────────────────

/// Which editor the shared status/save bar belongs to
/// (was `item: bool`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorKind {
    Item,
    Lang,
}

/// Snapshot undo/redo for one editor buffer. Checkpoints are
/// coalesced (typing is one step per ~800 ms pause, not per
/// keystroke) and capped; a new checkpoint clears the redo
/// stack. Text fields keep egui's own per-field undo while
/// focused — this history is the structural/whole-buffer one,
/// driven by the Undo/Redo buttons and Ctrl+Z/Y when no text
/// field has focus.
pub struct History<T: Clone> {
    past: Vec<T>,
    future: Vec<T>,
    last: Option<std::time::Instant>,
}

impl<T: Clone> Default for History<T> {
    fn default() -> Self {
        History {
            past: Vec::new(),
            future: Vec::new(),
            last: None,
        }
    }
}

impl<T: Clone> History<T> {
    const CAP: usize = 100;

    pub fn new(initial: T) -> Self {
        History {
            past: vec![initial],
            future: Vec::new(),
            last: None,
        }
    }

    /// Record `state` after a change. Coalesced checkpoints
    /// replace the top instead of pushing, so a typing burst is
    /// one undo step; `force` always pushes (structural ops).
    pub fn checkpoint(&mut self, state: &T, force: bool, eq: impl Fn(&T, &T) -> bool) {
        if self.past.last().is_some_and(|last| eq(last, state)) {
            return;
        }
        let now = std::time::Instant::now();
        let coalesce = !force
            && self
                .last
                .is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(800))
            && self.past.len() > 1;
        if coalesce {
            if let Some(top) = self.past.last_mut() {
                top.clone_from(state);
            }
        } else {
            self.past.push(state.clone());
            if self.past.len() > Self::CAP {
                self.past.remove(0);
            }
        }
        self.future.clear();
        self.last = Some(now);
    }

    pub const fn can_undo(&self) -> bool {
        self.past.len() > 1
    }

    pub const fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn undo(&mut self) -> Option<T> {
        if !self.can_undo() {
            return None;
        }
        let current = self.past.pop()?;
        self.future.push(current);
        self.last = None;
        self.past.last().cloned()
    }

    pub fn redo(&mut self) -> Option<T> {
        let next = self.future.pop()?;
        self.past.push(next.clone());
        self.last = None;
        Some(next)
    }

    /// One undo/redo button step (`do_undo` picks the
    /// direction; callers guard `do_undo || do_redo`).
    pub fn step(&mut self, do_undo: bool) -> Option<T> {
        if do_undo {
            self.undo()
        } else {
            self.redo()
        }
    }
}

pub struct ItemEditor {
    pub item: ModItem,
    /// Draft path prefix: interned into the item only on focus loss, so
    /// typing doesn't leak every intermediate string into the pool.
    pub prefix_draft: String,
    original: ModItem,
    pub source: Option<usize>,
    pub target_mod: Option<usize>,
    pub dirty: bool,
    pub history: History<ModItem>,
    /// Cached details() preview; invalidated on change/undo so
    /// an unchanged editor does not re-serialize every frame.
    pub preview: Option<String>,
    /// Text mode buffer; `Some` = text mode (form hidden,
    /// `item` holds the last valid parse). Invalid text
    /// blocks switch-back/save/add with the text intact.
    pub text: Option<TextBuffer>,
}

impl ItemEditor {
    /// Re-parse the text buffer into `item` after an edit.
    /// Valid: item/dirty/history follow the parsed row.
    /// Invalid: item keeps the last valid parse, dirty is
    /// set (unsaved work exists), error shows inline.
    fn sync_from_text(&mut self) {
        let Some(buffer) = &mut self.text else {
            return;
        };
        match modforge_core::services::item_from_xml_text(&buffer.text, &self.item) {
            Ok(parsed) => {
                buffer.error = None;
                buffer.warnings = parsed.warnings;
                if !parsed.item.same_content(&self.item) {
                    self.item = parsed.item;
                    self.preview = None;
                    let snapshot = self.item.clone();
                    self.history
                        .checkpoint(&snapshot, false, ModItem::same_content);
                }
                self.dirty = !self.item.same_content(&self.original);
            }
            Err(e) => {
                buffer.error = Some(e.0);
                buffer.warnings.clear();
                self.dirty = true;
            }
        }
    }

    /// The blocking error when text mode holds invalid XML.
    fn text_error(&self) -> Option<&str> {
        self.text.as_ref().and_then(|b| b.error.as_deref())
    }
}

pub struct LangEditor {
    pub entries: Vec<LangEntry>,
    pub language: Language,
    pub target_mod: Option<usize>,
    pub dirty: bool,
    pub history: History<Vec<LangEntry>>,
    /// Entries as loaded/last saved, for derived dirty.
    pub original: Vec<LangEntry>,
    /// Text mode buffer (table-row XML for these entries).
    pub text: Option<TextBuffer>,
}

impl LangEditor {
    fn sync_from_text(&mut self) {
        let Some(buffer) = &mut self.text else {
            return;
        };
        match modforge_core::localization::parse_table_entries_detailed(&buffer.text) {
            Ok((rows, warnings)) => {
                buffer.error = None;
                buffer.warnings = warnings;
                // Keep each surviving key's attribute link;
                // new keys are plain entries, removed keys go.
                let entries: Vec<LangEntry> = rows
                    .into_iter()
                    .map(|(key, value)| LangEntry {
                        attr: self
                            .entries
                            .iter()
                            .find(|e| e.key == key)
                            .and_then(|e| e.attr.clone()),
                        key,
                        value,
                    })
                    .collect();
                if entries != self.entries {
                    self.entries = entries;
                    let snapshot = self.entries.clone();
                    self.history.checkpoint(&snapshot, false, |a, b| a == b);
                }
                self.dirty = self.entries != self.original;
            }
            Err(e) => {
                buffer.error = Some(e.to_string());
                buffer.warnings.clear();
                self.dirty = true;
            }
        }
    }

    fn text_error(&self) -> Option<&str> {
        self.text.as_ref().and_then(|b| b.error.as_deref())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct LangEntry {
    pub attr: Option<String>,
    pub key: String,
    pub value: String,
}

// ── Single-row raw editor ─────────────────────────────────────────────────
//
// One table row / one localization entry cut out of its
// containing file with wrapper context (`single_raw` in
// core), Form | Text like the other editors. The whole-file
// Raw section is untouched; this is the additional scoped
// action. Save splices the row back into the containing
// file (loose in place; pak entries save-as/clone, like
// whole-file raw), siblings byte-identical.

/// What a single-row raw editor was opened for.
pub enum SingleRawTarget {
    Item {
        item: ModItem,
        source: Option<usize>,
        /// Duplicate occurrence in the containing file,
        /// from the selected duplicate's pool position.
        occurrence: usize,
    },
    Lang {
        key: String,
        value: String,
        language: Language,
        source: Option<usize>,
    },
}

impl SingleRawTarget {
    const fn source(&self) -> Option<usize> {
        match self {
            SingleRawTarget::Item { source, .. } | SingleRawTarget::Lang { source, .. } => *source,
        }
    }
    fn identity_label(&self) -> String {
        match self {
            SingleRawTarget::Item { item, .. } => {
                format!("{} '{}'", item.entry.class, item.id)
            }
            SingleRawTarget::Lang { key, language, .. } => {
                format!("{} '{key}'", language.display_name())
            }
        }
    }
}

/// Form-mode model of the scoped row.
pub enum SingleRawForm {
    Item(ModItem),
    Lang { key: String, value: String },
}

/// Loaded scoped state: containing file, extracted
/// wrapper+row, the editable scoped text and the Form
/// model synced with it.
pub struct SingleRawReady {
    pub entry: modforge_core::files::IndexedFile,
    pub scoped: modforge_core::single_raw::ScopedRaw,
    /// Scoped text as extracted/last saved: dirty is
    /// derived against it (invalid text is dirty too).
    pub original_text: String,
    pub buffer: TextBuffer,
    pub form: SingleRawForm,
    /// Row projection of the last valid text: the Form
    /// diff-sync baseline.
    pub baseline_row: XmlNode,
    pub anchor: modforge_core::row_anchor::RowAnchor,
    pub occurrence: modforge_core::single_raw::Occurrence,
    /// Unexported-mod stale note, as the whole-file raw
    /// section shows it.
    pub stale_note: Option<String>,
}

pub enum SingleRawState {
    Loading,
    Failed(String),
    Ready(Box<SingleRawReady>),
}

pub struct SingleRawEditor {
    pub generation: u64,
    pub target: SingleRawTarget,
    pub state: SingleRawState,
    pub text_mode: bool,
    pub dirty: bool,
    /// Clone-into-mod target (defaults to the source mod).
    pub clone_mod: Option<usize>,
    /// Undo/redo over valid scoped-text states (both
    /// modes write the same buffer, so one history
    /// covers Form and Text like the other editors).
    pub history: History<String>,
}

impl SingleRawEditor {
    pub fn identity_label(&self) -> String {
        // The Form model carries renames; the target is
        // the identity as opened (loading/failed states).
        match &self.state {
            SingleRawState::Ready(ready) => match &ready.form {
                SingleRawForm::Item(item) => {
                    format!("{} '{}'", item.entry.class, item.id)
                }
                SingleRawForm::Lang { key, .. } => match &self.target {
                    SingleRawTarget::Lang { language, .. } => {
                        format!("{} '{key}'", language.display_name())
                    }
                    SingleRawTarget::Item { .. } => key.clone(),
                },
            },
            _ => self.target.identity_label(),
        }
    }

    pub fn containing_label(&self) -> String {
        match &self.state {
            SingleRawState::Ready(ready) => ready.entry.location(),
            SingleRawState::Loading => "loading containing file".to_owned(),
            SingleRawState::Failed(_) => "containing file unavailable".to_owned(),
        }
    }

    pub fn recovery_text(&self) -> String {
        match &self.state {
            SingleRawState::Ready(ready) => ready.buffer.text.clone(),
            _ => self.target.identity_label(),
        }
    }

    pub fn remap_source(&mut self, remap: &dyn Fn(Option<usize>) -> Option<usize>) {
        match &mut self.target {
            SingleRawTarget::Item { source, .. } | SingleRawTarget::Lang { source, .. } => {
                *source = remap(*source);
            }
        }
        self.clone_mod = remap(self.clone_mod);
    }

    fn text_error(&self) -> Option<&str> {
        match &self.state {
            SingleRawState::Ready(ready) => ready.buffer.error.as_deref(),
            _ => None,
        }
    }

    /// Re-validate the scoped text after an edit: valid
    /// updates the Form model + baseline; invalid keeps
    /// the text intact, blocks switch-back/save, and is
    /// dirty (unsaved work exists).
    pub(crate) fn sync_from_text(&mut self) {
        let SingleRawState::Ready(ready) = &mut self.state else {
            return;
        };
        let text = ready.buffer.text.clone();
        let result = match &self.target {
            SingleRawTarget::Item { item, .. } => {
                modforge_core::single_raw::validate_item_text(&text, item, &ready.scoped).map(
                    |validated| {
                        (
                            SingleRawForm::Item(validated.item),
                            validated.row,
                            validated.warnings,
                        )
                    },
                )
            }
            SingleRawTarget::Lang { .. } => {
                modforge_core::single_raw::validate_lang_text(&text, &ready.scoped).map(
                    |validated| {
                        (
                            SingleRawForm::Lang {
                                key: validated.key,
                                value: validated.value,
                            },
                            validated.row,
                            validated.warnings,
                        )
                    },
                )
            }
        };
        let valid = result.is_ok();
        match result {
            Ok((form, row, warnings)) => {
                ready.form = form;
                ready.baseline_row = row;
                ready.buffer.error = None;
                ready.buffer.warnings = warnings;
            }
            Err(e) => {
                ready.buffer.error = Some(e.0);
                ready.buffer.warnings.clear();
            }
        }
        self.dirty = ready.buffer.text != ready.original_text || ready.buffer.error.is_some();
        if valid {
            let text = ready.buffer.text.clone();
            self.history.checkpoint(&text, false, String::eq);
        }
    }

    /// Push a Form edit into the scoped text via trivia
    /// diff-sync (only touched fields rewrite; row
    /// comments/layout survive), then re-derive dirty.
    pub(crate) fn sync_from_form(&mut self) {
        let SingleRawState::Ready(ready) = &mut self.state else {
            return;
        };
        let edited_row = match &ready.form {
            SingleRawForm::Item(item) => {
                let text = modforge_core::services::item_to_xml_text(item);
                match modforge_core::xml::parse_str(&text) {
                    Some(row) => row,
                    None => return,
                }
            }
            SingleRawForm::Lang { key, value } => {
                modforge_core::single_raw::lang_row_with(&ready.baseline_row, key, value)
            }
        };
        let (row_tag, row_tag_ci) = match &self.target {
            SingleRawTarget::Item { item, .. } => (item.entry.xml_obj_name, false),
            SingleRawTarget::Lang { .. } => ("Row", true),
        };
        let text = modforge_core::single_raw::scoped_text_with_form_row(
            &ready.scoped,
            &ready.buffer.text,
            row_tag,
            row_tag_ci,
            &ready.baseline_row,
            &edited_row,
        );
        ready.buffer.text = text;
        ready.baseline_row = edited_row;
        // A Form edit can make the row invalid (id
        // attribute removed/emptied, lang key cleared):
        // surface it like a text error, blocking save,
        // without replacing the Form model being typed in.
        let validation = match &self.target {
            SingleRawTarget::Item { item, .. } => modforge_core::single_raw::validate_item_text(
                &ready.buffer.text,
                item,
                &ready.scoped,
            )
            .map(|v| v.warnings),
            SingleRawTarget::Lang { .. } => {
                modforge_core::single_raw::validate_lang_text(&ready.buffer.text, &ready.scoped)
                    .map(|v| v.warnings)
            }
        };
        let valid = validation.is_ok();
        match validation {
            Ok(warnings) => {
                ready.buffer.error = None;
                ready.buffer.warnings = warnings;
            }
            Err(e) => {
                ready.buffer.error = Some(e.0);
                ready.buffer.warnings.clear();
            }
        }
        self.dirty = ready.buffer.text != ready.original_text || ready.buffer.error.is_some();
        if valid {
            let text = ready.buffer.text.clone();
            self.history.checkpoint(&text, false, String::eq);
        }
    }

    /// One undo/redo step: restore the scoped text and
    /// re-derive the Form model from it. History only
    /// holds valid states, and stepping is blocked while
    /// the current text is invalid (it would discard the
    /// broken text), like the other editors.
    pub(crate) fn history_step(&mut self, do_undo: bool) {
        if self.text_error().is_some() {
            return;
        }
        let Some(text) = self.history.step(do_undo) else {
            return;
        };
        if let SingleRawState::Ready(ready) = &mut self.state {
            ready.buffer.text = text;
        }
        self.sync_from_text();
    }
}

/// Duplicate occurrence of `item` among pool rows with the
/// same identity in the same file: pool order is file
/// order, and duplicates that differ in content are told
/// apart by content; identical duplicates are
/// interchangeable, so the first identical one is exact.
pub fn single_raw_occurrence(pool: &[ModItem], item: &ModItem) -> usize {
    let same_identity = |row: &ModItem| {
        row.entry.class == item.entry.class && row.id == item.id && row.path == item.path
    };
    for (occurrence, row) in pool.iter().filter(|row| same_identity(row)).enumerate() {
        if row.same_content(item) {
            return occurrence;
        }
    }
    0
}

enum SingleRawAction {
    None,
    Save,
    SaveAs,
    Clone,
    Back,
}

/// Keep `item.id` and its id attribute(s) one value in
/// Form mode: the id is rebuilt from the attributes, as
/// in text mode (the XML owns the id; renaming is editing
/// the id attribute).
fn sync_item_id_attrs(item: &mut ModItem) {
    item.id = item
        .entry
        .id_keys()
        .map(|key| {
            item.find_attr_exact(key)
                .map_or_else(String::new, Attribute::serialize)
        })
        .collect::<Vec<_>>()
        .join("+");
}

/// Worker half of opening single-row raw: resolve the
/// containing file (the row's own pak/loose file, never a
/// namesake), read it, cut the row out with its wrapper,
/// and validate the scoped text into the Form model.
fn load_single_raw(
    target: &SingleRawTarget,
    root: &std::path::Path,
    root_is_mod: bool,
    stale_note: Option<String>,
) -> Result<SingleRawReady, String> {
    use modforge_core::row_anchor::{ContainingFile, RowAnchor};
    use modforge_core::single_raw::Occurrence;
    let (containing, anchor, occurrence) = match &target {
        SingleRawTarget::Item {
            item, occurrence, ..
        } => (
            modforge_core::row_anchor::resolve_item_file(root, root_is_mod, item),
            RowAnchor::for_item(item),
            Occurrence::Nth(*occurrence),
        ),
        SingleRawTarget::Lang { key, language, .. } => (
            modforge_core::row_anchor::resolve_lang_file(root, *language, key),
            RowAnchor::for_lang_key(key),
            // The pool value is the last duplicate's.
            Occurrence::Last,
        ),
    };
    let entry = match containing {
        ContainingFile::Found(entry) => *entry,
        ContainingFile::NotOnDisk(message) | ContainingFile::RowNotInFile(message) => {
            return Err(message);
        }
    };
    let bytes = modforge_core::files::read_indexed(&entry).map_err(|e| e.to_string())?;
    let scoped =
        modforge_core::single_raw::extract_scoped(&bytes, &anchor, occurrence).map_err(|e| e.0)?;
    let text = scoped.text();
    let (form, baseline_row, warnings) = match &target {
        SingleRawTarget::Item { item, .. } => {
            let validated = modforge_core::single_raw::validate_item_text(&text, item, &scoped)
                .map_err(|e| e.0)?;
            (
                SingleRawForm::Item(validated.item),
                validated.row,
                validated.warnings,
            )
        }
        SingleRawTarget::Lang { .. } => {
            let validated =
                modforge_core::single_raw::validate_lang_text(&text, &scoped).map_err(|e| e.0)?;
            (
                SingleRawForm::Lang {
                    key: validated.key,
                    value: validated.value,
                },
                validated.row,
                validated.warnings,
            )
        }
    };
    let mut buffer = TextBuffer::new(text.clone());
    buffer.warnings = warnings;
    Ok(SingleRawReady {
        entry,
        scoped,
        original_text: text,
        buffer,
        form,
        baseline_row,
        anchor,
        occurrence,
        stale_note,
    })
}

pub struct StormEditor {
    /// The item's body *is* the storm being edited — one source of truth.
    pub item: ModItem,
    pub target_mod: Option<usize>,
    pub selected: Option<usize>,
    pub dirty: bool,
    pub history: History<ModItem>,
    /// Cached serialize() XML preview, as ItemEditor::preview.
    pub preview: Option<String>,
    /// Item as loaded/last saved, for derived dirty.
    pub original: ModItem,
    /// Text mode buffer (whole storm XML).
    pub text: Option<TextBuffer>,
}

impl StormEditor {
    /// Invariant: only constructed in `open_item_editor` for items
    /// where `item.is_storm()`, and the body is never swapped for a
    /// non-storm one, so the storm body is always present.
    pub const fn storm(&self) -> &Storm {
        self.item
            .storm()
            .expect("StormEditor is only built from a storm item")
    }
    pub const fn storm_mut(&mut self) -> &mut Storm {
        self.item
            .storm_mut()
            .expect("StormEditor is only built from a storm item")
    }

    fn sync_from_text(&mut self) {
        let Some(buffer) = &mut self.text else {
            return;
        };
        match modforge_core::services::item_from_xml_text(&buffer.text, &self.item) {
            Ok(parsed) => {
                buffer.error = None;
                buffer.warnings = parsed.warnings;
                if !parsed.item.same_content(&self.item) {
                    self.item = parsed.item;
                    self.preview = None;
                    let rules = self.storm().rules.len();
                    self.selected = self.selected.filter(|i| *i < rules);
                    let snapshot = self.item.clone();
                    self.history
                        .checkpoint(&snapshot, false, ModItem::same_content);
                }
                self.dirty = !self.item.same_content(&self.original);
            }
            Err(e) => {
                buffer.error = Some(e.0);
                buffer.warnings.clear();
                self.dirty = true;
            }
        }
    }

    fn text_error(&self) -> Option<&str> {
        self.text.as_ref().and_then(|b| b.error.as_deref())
    }
}

impl App {
    /// Ctrl+S: save whatever editor page is showing.
    pub fn save_current_page(&mut self) {
        // Ctrl+S is handled before the splash gate in ui_inner:
        // during boot/reload there is nothing to save into.
        if self.forge.is_none() {
            return;
        }
        match self.page {
            Page::ItemEdit => self.save_item_editor(),
            Page::LangEdit => self.save_lang_editor(),
            Page::SingleRaw => self.save_single_raw(),
            Page::Storm => self.save_storm_editor(),
            Page::Config => self.save_config(),
            Page::Loadouts => self.save_loadouts(),
            // Mod Editor: same Save button path (manifest
            // + mod.cfg, form validation first — invalid
            // manifest text blocks it, text intact).
            Page::ModEdit => {
                if let Some(index) = self.edit_mod {
                    self.save_mod(index);
                }
            }
            // Browser: save by active kind. The typed editor
            // wins while it is dirty; with typed work clean,
            // Ctrl+S saves unsaved raw XML in the detail's
            // raw section (row kinds are raw-only here: their
            // typed editors are their own pages; Audio saves
            // through its actions, not Ctrl+S). Clean typed
            // kinds still run their save (it no-ops or warns
            // raw-dirty itself), as before.
            Page::Browser => {
                let kind = self.browser.kind;
                let typed_dirty = match kind {
                    BrowserKind::Scripts => self.scripts.dirty,
                    BrowserKind::Materials => self.materials.dirty,
                    BrowserKind::Adb => self.adb.dirty,
                    _ => false,
                };
                match kind {
                    BrowserKind::Textures => {
                        self.save_file_xml(crate::app::FilesTarget::Textures);
                    }
                    BrowserKind::Files => {
                        self.save_file_xml(crate::app::FilesTarget::Shared);
                    }
                    BrowserKind::Audio => {}
                    _ if !typed_dirty && self.files.dirty() => {
                        self.save_file_xml(crate::app::FilesTarget::Shared);
                    }
                    BrowserKind::Scripts => {
                        let mod_id = self.scripts.mod_id.clone();
                        if !mod_id.is_empty() {
                            self.scripts_save(&mod_id);
                        }
                    }
                    BrowserKind::Materials => self.save_material(),
                    BrowserKind::Adb => self.save_adb(),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub fn open_item_editor(&mut self, item: ModItem, source: Option<usize>) {
        // Opening overwrites the same-kind editor; a dirty one
        // must be confirmed away first. (A dirty editor of the
        // other kind is retained, not lost, so it doesn't prompt.)
        let overwrites_dirty = if item.is_storm() {
            self.storm_editor.as_ref().is_some_and(|e| e.dirty)
        } else {
            self.item_editor.as_ref().is_some_and(|e| e.dirty)
        };
        if overwrites_dirty && !self.discard_confirmed {
            self.confirm_discard(crate::app::PendingDiscard::OpenItemEditor(item, source));
            return;
        }
        if item.is_storm() {
            self.storm_editor = Some(StormEditor {
                preview: None,
                history: History::new(item.clone()),
                original: item.clone(),
                text: None,
                item,
                target_mod: source,
                selected: Some(0),
                dirty: false,
            });
            self.navigate(Page::Storm);
            return;
        }
        self.item_editor = Some(ItemEditor {
            text: None,
            preview: None,
            history: History::new(item.clone()),
            prefix_draft: item.path_prefix().unwrap_or_default().to_owned(),
            original: item.clone(),
            item,
            source,
            target_mod: source,
            dirty: false,
        });
        self.navigate(Page::ItemEdit);
    }

    pub fn open_lang_editor_item(&mut self, item: &ModItem) {
        if self.lang_editor.as_ref().is_some_and(|e| e.dirty) && !self.discard_confirmed {
            self.confirm_discard(crate::app::PendingDiscard::OpenLangEditorItem(item.clone()));
            return;
        }
        let language = self.lang_choice();
        let entries: Vec<LangEntry> = item
            .lang_attributes()
            .iter()
            .map(|a| {
                let key = a.serialize();
                LangEntry {
                    attr: Some(a.name.to_owned()),
                    value: self.lookup_local(language, &key).unwrap_or_default(),
                    key,
                }
            })
            .collect();
        self.lang_editor = Some(LangEditor {
            history: History::new(entries.clone()),
            original: entries.clone(),
            text: None,
            entries,
            language,
            target_mod: self.lang_source().or_else(|| self.item_source()),
            dirty: false,
        });
        self.navigate(Page::LangEdit);
    }

    pub fn open_lang_editor_standalone(&mut self, key: String, value: String) {
        if self.lang_editor.as_ref().is_some_and(|e| e.dirty) && !self.discard_confirmed {
            self.confirm_discard(crate::app::PendingDiscard::OpenLangEditorStandalone(
                key, value,
            ));
            return;
        }
        let entries = vec![LangEntry {
            attr: None,
            key,
            value,
        }];
        self.lang_editor = Some(LangEditor {
            history: History::new(entries.clone()),
            original: entries.clone(),
            text: None,
            entries,
            language: self.lang_choice(),
            target_mod: self.lang_source(),
            dirty: false,
        });
        self.navigate(Page::LangEdit);
    }

    /// Mod maps first (any loaded mod), then base game.
    fn lookup_local(&self, lang: Language, key: &str) -> Option<String> {
        let forge = self.forge.as_ref()?;
        forge
            .mods
            .iter()
            .chain([&forge.game])
            .find_map(|m| m.localizations.get(&lang).and_then(|map| map.get(key)))
            .cloned()
    }

    // ── Item edit page ────────────────────────────────────────────────────

    /// Target-mod selector + primary action button; returns the
    /// (possibly changed) target and whether the button was clicked.
    fn empty_editor(&mut self, ui: &mut egui::Ui, key: &str) {
        ui.label(self.t(key));
        if ui.button(self.t("ui_back")).clicked() {
            self.navigate_back();
        }
    }

    fn target_mod_toolbar(
        &self,
        ui: &mut egui::Ui,
        id_salt: &'static str,
        target: Option<usize>,
        button_label: &str,
    ) -> (Option<usize>, bool) {
        let mut target = target;
        ui.label(self.t("ui_target_mod"));
        self.mod_selector(ui, id_salt, &mut target, false, None);
        let clicked = primary_button(ui, button_label).clicked();
        (target, clicked)
    }

    pub fn item_edit_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_item_edit"));
        let Some(target) = self.item_editor.as_ref().map(|e| e.target_mod) else {
            self.empty_editor(ui, "ui_no_item");
            return;
        };
        // toolbar
        let label = self.t("ui_add_to_mod");
        let mut add_to_mod = false;
        let mut new_target = target;
        ui.horizontal(|ui| {
            (new_target, add_to_mod) =
                self.target_mod_toolbar(ui, "item_target_mod", target, &label);
        });
        if let Some(editor) = &mut self.item_editor {
            editor.target_mod = new_target;
        }
        if add_to_mod {
            self.item_editor_add_to_mod();
        }
        ui.add_space(8.0);
        // Form | Text toggle at the top: text mode edits
        // the row element as XML (deep structures are
        // easier typed than clicked); switching back is
        // blocked while the text does not parse, with the
        // error shown inline and the text kept intact.
        let (form_label, text_label) = (self.t("ui_edit_form"), self.t("ui_edit_text"));
        let text_mode = self.item_editor.as_ref().is_some_and(|e| e.text.is_some());
        if let Some(to_text) = form_text_toggle(ui, text_mode, &form_label, &text_label) {
            if to_text {
                if let Some(editor) = &mut self.item_editor {
                    let text = modforge_core::services::item_to_xml_text(&editor.item);
                    editor.text = Some(TextBuffer::new(text));
                }
            } else if let Some(error) = self
                .item_editor
                .as_ref()
                .and_then(|e| e.text_error().map(str::to_owned))
            {
                self.error(error);
            } else if let Some(editor) = &mut self.item_editor {
                editor.text = None;
                editor.preview = None;
            }
        }

        let lang = self.ui_language();
        let labels = [
            "ui_path_prefix",
            "ui_clear_prefix",
            "ui_copy_prefix",
            "ui_id",
            "ui_generate_id",
            "ui_copy_id",
            "ui_attributes",
            "ui_attribute",
            "ui_live_preview",
            "ui_copy_console_command",
        ]
        .map(|k| crate::app::tr_of(self.ui.as_ref(), lang, k));
        // add_to_mod above may have closed/replaced the editor;
        // render nothing rather than panic if it is gone.
        let Some(editor) = self.item_editor.as_mut() else {
            return;
        };
        let mut changed = false;
        card(ui, "", |ui| {
            ui.horizontal(|ui| {
                ui.label(labels[0].as_ref());
                let resp = ui.text_edit_singleline(&mut editor.prefix_draft);
                // Apply live (not only on focus loss) so the
                // preview below always shows the edited item.
                if resp.changed() || resp.lost_focus() {
                    let trimmed_len = editor.prefix_draft.trim().len();
                    if editor.prefix_draft.trim() != editor.item.path_prefix().unwrap_or_default() {
                        if trimmed_len == 0 {
                            editor.item.remove_path_prefix();
                        } else {
                            let prefix = editor.prefix_draft.trim().to_owned();
                            editor.item.set_path_prefix(&prefix);
                        }
                        changed = true;
                    }
                    if resp.lost_focus() && trimmed_len != editor.prefix_draft.len() {
                        let start =
                            editor.prefix_draft.len() - editor.prefix_draft.trim_start().len();
                        editor.prefix_draft.drain(..start);
                        editor.prefix_draft.truncate(trimmed_len);
                    }
                }
                if ui.button(labels[1].as_ref()).clicked() {
                    editor.prefix_draft.clear();
                    if editor.item.path_prefix().is_some() {
                        editor.item.remove_path_prefix();
                        changed = true;
                    }
                }
                if ui.button(labels[2].as_ref()).clicked() {
                    ui.ctx()
                        .copy_text(editor.item.path_prefix().unwrap_or_default().to_owned());
                }
            });
            ui.horizontal(|ui| {
                ui.label(format!("{} ({})", labels[3], editor.item.entry.id_key));
                // In text mode the XML id attribute owns the
                // id; the field shows it read-only so the
                // two cannot desync.
                let in_text = editor.text.is_some();
                changed |= ui
                    .add_enabled(!in_text, egui::TextEdit::singleline(&mut editor.item.id))
                    .changed();
                if ui
                    .add_enabled(!in_text, egui::Button::new(labels[4].as_ref()))
                    .clicked()
                {
                    editor.item.id = modforge_core::util::new_uuid();
                    changed = true;
                }
                if ui.button(labels[5].as_ref()).clicked() {
                    ui.ctx().copy_text(editor.item.id.clone());
                }
                if let Some(command) = editor.item.console_command()
                    && ui
                        .button(labels[9].as_ref())
                        .on_hover_text(&command)
                        .clicked()
                {
                    ui.ctx().copy_text(command);
                }
            });
            ui.label(
                egui::RichText::new(format!(
                    "{} · {}",
                    editor.item.entry.class, editor.item.path
                ))
                .color(MUTED)
                .size(12.0),
            );
        });

        // Scope widget ids per item + attribute: the XML tree editor's
        // collapsing headers key their open state on the ui id, so
        // without this every XmlNode attribute (Material[0..8] on a
        // ClothingMaterial) shares one header state and opening one
        // huge tree opens them all. `original.id` is stable while the
        // id field itself is being edited.
        let editor_scope = format!("{}:{}", editor.item.path, editor.original.id);
        if editor.text.is_some() {
            let mut text_changed = false;
            card(ui, labels[6].as_ref(), |ui| {
                if let Some(buffer) = &mut editor.text {
                    text_changed =
                        text_buffer_ui(ui, buffer, ("item_text", &editor_scope), 28, "Item XML");
                }
            });
            if text_changed {
                editor.sync_from_text();
            }
        } else {
            card(ui, labels[6].as_ref(), |ui| {
                let mut remove_attr: Option<usize> = None;
                for (i, attr) in editor
                    .item
                    .attributes_mut()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    if ui
                        .push_id((&editor_scope, i), |ui| attribute_editor(ui, attr))
                        .inner
                    {
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        if remove_button(ui) {
                            remove_attr = Some(i);
                        }
                    });
                    ui.separator();
                }
                if let Some(i) = remove_attr {
                    if let Some(attrs) = editor.item.attributes_mut() {
                        attrs.remove(i);
                    }
                    changed = true;
                }
                ui.horizontal(|ui| {
                    if ui.button(format!("＋ {}", labels[7])).clicked() {
                        if let Some(attrs) = editor.item.attributes_mut() {
                            attrs.push(Attribute::string("new_attribute", ""));
                        }
                        changed = true;
                    }
                });
            });
        }
        if changed {
            editor.dirty =
                !editor.item.same_content(&editor.original) || editor.text_error().is_some();
            editor.preview = None;
            let snapshot = editor.item.clone();
            editor
                .history
                .checkpoint(&snapshot, false, ModItem::same_content);
        }
        // Live preview: cached; every edit path above sets
        // `changed` (invalidating it) and undo/redo clear it,
        // so it recomputes exactly when the item changes —
        // not details() on every frame.
        if editor.preview.is_none() {
            editor.preview = Some(editor.item.details());
        }

        // Live preview (form mode; in text mode the XML
        // itself is the preview, never a stale card).
        if editor.text.is_none() {
            card(ui, labels[8].as_ref(), |ui| {
                ui.label(
                    egui::RichText::new(editor.preview.as_deref().unwrap_or_default())
                        .monospace()
                        .size(12.0),
                );
            });
        }

        self.edit_status_and_buttons(ui, EditorKind::Item);
    }

    fn edit_status_and_buttons(&mut self, ui: &mut egui::Ui, kind: EditorKind) {
        let dirty = match kind {
            EditorKind::Item => self.item_editor.as_ref().map(|e| e.dirty),
            EditorKind::Lang => self.lang_editor.as_ref().map(|e| e.dirty),
        }
        .unwrap_or_default();
        ui.horizontal(|ui| {
            let (text, color) = if dirty {
                (self.t("ui_unsaved_changes"), WARNING)
            } else {
                (self.t("ui_no_pending_changes"), SUCCESS)
            };
            ui.label(egui::RichText::new(text).color(color).italics());
        });
        // Undo/redo: buttons always; Ctrl+Z/Y only when no text
        // field has focus (focused fields keep egui's own undo).
        // History buttons are blocked while text mode holds
        // invalid text: history only contains valid parses,
        // stepping would discard the broken text. The text
        // field's own Ctrl+Z still works while focused.
        let (can_undo, can_redo) = match kind {
            EditorKind::Item => self.item_editor.as_ref().map_or((false, false), |e| {
                let ok = e.text_error().is_none();
                (ok && e.history.can_undo(), ok && e.history.can_redo())
            }),
            EditorKind::Lang => self.lang_editor.as_ref().map_or((false, false), |e| {
                let ok = e.text_error().is_none();
                (ok && e.history.can_undo(), ok && e.history.can_redo())
            }),
        };
        let (undo_label, redo_label, hint) = (
            self.tr("ui_undo"),
            self.tr("ui_redo"),
            self.tr("ui_undo_hint"),
        );
        let mut action = (false, false);
        ui.horizontal(|ui| {
            action = undo_redo_buttons(
                ui,
                &undo_label,
                &redo_label,
                can_undo,
                can_redo,
                Some(&hint),
            );
        });
        let (do_undo, do_redo) = action;
        if do_undo || do_redo {
            match kind {
                EditorKind::Item => {
                    if let Some(editor) = &mut self.item_editor {
                        let state = editor.history.step(do_undo);
                        if let Some(item) = state {
                            editor.item = item;
                            editor.preview = None;
                            editor.dirty = !editor.item.same_content(&editor.original);
                            editor.prefix_draft =
                                editor.item.path_prefix().unwrap_or_default().to_owned();
                            if editor.text.is_some() {
                                let text = modforge_core::services::item_to_xml_text(&editor.item);
                                editor.text = Some(TextBuffer::new(text));
                            }
                        }
                    }
                }
                EditorKind::Lang => {
                    if let Some(editor) = &mut self.lang_editor {
                        let state = editor.history.step(do_undo);
                        if let Some(entries) = state {
                            editor.entries = entries;
                            editor.dirty = editor.entries != editor.original;
                            if editor.text.is_some() {
                                let text = modforge_core::localization::render_table_entries(
                                    editor
                                        .entries
                                        .iter()
                                        .map(|e| (e.key.as_str(), e.value.as_str())),
                                );
                                editor.text = Some(TextBuffer::new(text));
                            }
                        }
                    }
                }
            }
        }
        ui.horizontal(|ui| {
            if primary_button(ui, &self.t("ui_save_changes")).clicked() {
                match kind {
                    EditorKind::Item => self.save_item_editor(),
                    EditorKind::Lang => self.save_lang_editor(),
                }
            }
            if danger_button(ui, &self.t("ui_back")).clicked() {
                self.navigate_back();
            }
        });
    }

    fn validate_editor_item(&self, item: &ModItem) -> Result<(), Error> {
        if item.id.trim().is_empty() {
            return Err(Error::msg(self.t("ui_no_item")));
        }
        if let Some((name, v)) = item.attributes().iter().find_map(|attr| match &attr.value {
            AttrValue::Uuid(v) if !v.is_empty() && !modforge_core::util::is_uuid(v) => {
                Some((attr.name, v))
            }
            _ => None,
        }) {
            return Err(Error::msg(format!("{name}: '{v}' is not a valid UUID")));
        }
        Ok(())
    }

    fn save_item_editor(&mut self) {
        let Some(editor) = &self.item_editor else {
            return;
        };
        if let Some(error) = editor.text_error().map(str::to_owned) {
            self.error(error);
            return;
        }
        let source = editor.source;
        if let Err(msg) = self.validate_editor_item(&editor.item) {
            self.error(msg.to_string());
            return;
        }
        match source {
            Some(mod_index) => {
                if !self.ensure_mod_loaded_sync(mod_index) {
                    return;
                }
                // Two copies are inherent: one lands in the mod, one
                // becomes the editor's new "original" snapshot.
                let Self {
                    forge, item_editor, ..
                } = self;
                if let Some(editor) = item_editor.as_mut() {
                    if let Some(m) = forge.as_mut().and_then(|f| f.mods.get_mut(mod_index)) {
                        upsert_item(&mut m.items, &editor.original, editor.item.clone());
                    }
                    editor.original.clone_from(&editor.item);
                    editor.dirty = false;
                }
                self.mark_unexported(mod_index);
                self.success_key("ui_item_changes_saved", &[]);
            }
            None => {
                // base-game item: saving means putting the edited copy in a mod
                self.item_editor_add_to_mod();
            }
        }
    }

    fn item_editor_add_to_mod(&mut self) {
        if let Some(error) = self
            .item_editor
            .as_ref()
            .and_then(|e| e.text_error().map(str::to_owned))
        {
            self.error(error);
            return;
        }
        let Some(mut editor) = self.item_editor.take() else {
            return;
        };
        let Some(target) = editor.target_mod else {
            self.item_editor = Some(editor);
            self.warn_key("ui_select_mod_first", &[]);
            return;
        };
        if let Err(msg) = self.validate_editor_item(&editor.item) {
            self.item_editor = Some(editor);
            self.error(msg.to_string());
            return;
        }
        self.add_item_to_mod(&editor.item, target);
        editor.dirty = false;
        editor.source = Some(target);
        editor.original.clone_from(&editor.item);
        self.item_editor = Some(editor);
    }

    // ── Lang edit page ────────────────────────────────────────────────────

    pub fn lang_edit_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_localization_edit"));
        let Some(current) = self.lang_editor.as_ref().map(|e| e.language) else {
            self.empty_editor(ui, "ui_local_not_found");
            return;
        };
        let mut add_to_mod = false;
        ui.horizontal(|ui| {
            let mut chosen = current;
            language_selector(ui, "lang_edit_lang", &self.t("ui_lang"), &mut chosen);
            if chosen != current {
                if self.lang_editor.as_ref().is_some_and(|e| e.dirty) {
                    // Java silently discarded edits here; refuse instead.
                    self.warn_key("ui_unsaved_changes", &[]);
                } else {
                    let values: Vec<String> = self
                        .lang_editor
                        .as_ref()
                        .map(|editor| {
                            editor
                                .entries
                                .iter()
                                .map(|e| self.lookup_local(chosen, &e.key).unwrap_or_default())
                                .collect()
                        })
                        .unwrap_or_default();
                    if let Some(editor) = &mut self.lang_editor {
                        editor.language = chosen;
                        for (entry, value) in editor.entries.iter_mut().zip(values) {
                            entry.value = value;
                        }
                        editor.original.clone_from(&editor.entries);
                        editor.text = None;
                        editor.history = History::new(editor.entries.clone());
                    }
                    self.set_lang_choice(chosen);
                }
            }
            let label = self.t("ui_add_to_mod");
            let target = self.lang_editor.as_ref().and_then(|e| e.target_mod);
            let (target, clicked) = self.target_mod_toolbar(ui, "lang_target_mod", target, &label);
            if let Some(editor) = &mut self.lang_editor {
                editor.target_mod = target;
            }
            add_to_mod = clicked;
        });
        if add_to_mod {
            self.save_lang_editor();
        }
        ui.add_space(8.0);
        // Form | Text: text mode is the table-row XML for
        // exactly these entries (whole-file text lives in
        // the Localization raw section).
        let (form_label, text_label) = (self.t("ui_edit_form"), self.t("ui_edit_text"));
        let text_mode = self.lang_editor.as_ref().is_some_and(|e| e.text.is_some());
        if let Some(to_text) = form_text_toggle(ui, text_mode, &form_label, &text_label) {
            if to_text {
                if let Some(editor) = &mut self.lang_editor {
                    let text = modforge_core::localization::render_table_entries(
                        editor
                            .entries
                            .iter()
                            .map(|e| (e.key.as_str(), e.value.as_str())),
                    );
                    editor.text = Some(TextBuffer::new(text));
                }
            } else if let Some(error) = self
                .lang_editor
                .as_ref()
                .and_then(|e| e.text_error().map(str::to_owned))
            {
                self.error(error);
            } else if let Some(editor) = &mut self.lang_editor {
                editor.text = None;
            }
        }
        if self
            .lang_editor
            .as_ref()
            .is_some_and(|e| e.entries.is_empty() && e.text.is_none())
        {
            ui.label(self.t("ui_local_not_found"));
        }
        let mut changed = false;
        let Some(editor) = self.lang_editor.as_mut() else {
            return;
        };
        if editor.text.is_some() {
            let mut text_changed = false;
            card(ui, "", |ui| {
                if let Some(buffer) = &mut editor.text {
                    text_changed = text_buffer_ui(ui, buffer, "lang_text", 24, "Localization XML");
                }
            });
            if text_changed {
                editor.sync_from_text();
            }
            self.edit_status_and_buttons(ui, EditorKind::Lang);
            return;
        }
        for entry in &mut editor.entries {
            card(ui, "", |ui| {
                if let Some(attr) = &entry.attr {
                    ui.label(egui::RichText::new(attr).color(ACCENT).strong());
                }
                ui.horizontal(|ui| {
                    ui.monospace(&entry.key);
                    if icon_small_button(ui, "❐", "Copy key") {
                        ui.ctx().copy_text(entry.key.clone());
                    }
                });
                changed |= ui
                    .add(
                        egui::TextEdit::multiline(&mut entry.value)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    )
                    .changed();
            });
        }
        if changed && let Some(editor) = &mut self.lang_editor {
            editor.dirty = editor.entries != editor.original;
            let snapshot = editor.entries.clone();
            editor.history.checkpoint(&snapshot, false, |a, b| a == b);
        }
        self.edit_status_and_buttons(ui, EditorKind::Lang);
    }

    fn save_lang_editor(&mut self) {
        let Some(editor) = &self.lang_editor else {
            return;
        };
        if let Some(error) = editor.text_error().map(str::to_owned) {
            self.error(error);
            return;
        }
        if editor.entries.is_empty() {
            self.warn_key("ui_no_entries_to_add", &[]);
            return;
        }
        let Some(target) = editor.target_mod else {
            self.warn_key("ui_select_mod_first", &[]);
            return;
        };
        let language = editor.language;
        let entries: IndexMap<String, String> = editor
            .entries
            .iter()
            .map(|e| (e.key.clone(), e.value.clone()))
            .collect();
        let count = entries.len();
        if !self.ensure_mod_loaded_sync(target) {
            return;
        }
        let Some(m) = self.forge.as_mut().and_then(|f| f.mods.get_mut(target)) else {
            self.warn_key("ui_select_mod_first", &[]);
            return;
        };
        m.add_local(language, entries);
        if let Some(e) = &mut self.lang_editor {
            e.dirty = false;
            e.original.clone_from(&e.entries);
        }
        self.mark_unexported(target);
        self.success_key("ui_entries_added", &[&count.to_string()]);
    }

    // ── Single-row raw page ───────────────────────────────────────────────

    pub fn open_single_raw_item(
        &mut self,
        item: ModItem,
        source: Option<usize>,
        occurrence: usize,
    ) {
        if self.single_raw_editor.as_ref().is_some_and(|e| e.dirty) && !self.discard_confirmed {
            self.confirm_discard(crate::app::PendingDiscard::OpenSingleRawItem(
                item, source, occurrence,
            ));
            return;
        }
        self.open_single_raw(SingleRawTarget::Item {
            item,
            source,
            occurrence,
        });
    }

    pub fn open_single_raw_lang(
        &mut self,
        key: String,
        value: String,
        language: Language,
        source: Option<usize>,
    ) {
        if self.single_raw_editor.as_ref().is_some_and(|e| e.dirty) && !self.discard_confirmed {
            self.confirm_discard(crate::app::PendingDiscard::OpenSingleRawLang(
                key, value, language, source,
            ));
            return;
        }
        self.open_single_raw(SingleRawTarget::Lang {
            key,
            value,
            language,
            source,
        });
    }

    /// The click is the deliberate trigger (nothing loads
    /// by itself): navigate at once with a loading
    /// placeholder, resolve + read + extract the
    /// containing file on a worker, drop stale landings
    /// by generation.
    fn open_single_raw(&mut self, target: SingleRawTarget) {
        let lang = matches!(target, SingleRawTarget::Lang { .. });
        let Some((root, root_is_mod, stale_note)) = self.row_raw_root(target.source(), lang) else {
            self.warn_key("ui_single_raw_unavailable", &[]);
            return;
        };
        self.single_raw_generation += 1;
        let generation = self.single_raw_generation;
        let clone_mod = target.source();
        // Worker inputs, cloned only for the spawn.
        let job_target = match &target {
            SingleRawTarget::Item {
                item, occurrence, ..
            } => SingleRawTarget::Item {
                item: item.clone(),
                source: target.source(),
                occurrence: *occurrence,
            },
            SingleRawTarget::Lang {
                key,
                value,
                language,
                ..
            } => SingleRawTarget::Lang {
                key: key.clone(),
                value: value.clone(),
                language: *language,
                source: target.source(),
            },
        };
        self.single_raw_editor = Some(SingleRawEditor {
            generation,
            target,
            state: SingleRawState::Loading,
            text_mode: false,
            dirty: false,
            clone_mod,
            history: History::default(),
        });
        self.navigate(Page::SingleRaw);
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            let result = load_single_raw(&job_target, &root, root_is_mod, stale_note);
            let _ = tx.send(crate::jobs::JobMsg::SingleRawLoaded(
                generation,
                result.map(Box::new),
            ));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    pub fn on_single_raw_loaded(
        &mut self,
        generation: u64,
        result: Result<Box<SingleRawReady>, String>,
    ) {
        let Some(editor) = &mut self.single_raw_editor else {
            return;
        };
        if editor.generation != generation {
            return;
        }
        editor.state = match result {
            Ok(ready) => {
                editor.history = History::new(ready.original_text.clone());
                SingleRawState::Ready(ready)
            }
            Err(message) => SingleRawState::Failed(message),
        };
        editor.dirty = false;
    }

    pub fn single_raw_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_single_raw"));
        let Some(editor) = &self.single_raw_editor else {
            self.empty_editor(ui, "ui_no_item");
            return;
        };
        ui.label(
            egui::RichText::new(editor.identity_label())
                .strong()
                .size(16.0),
        );
        match &editor.state {
            SingleRawState::Loading => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(self.t("ui_single_raw_loading"));
                });
                if danger_button(ui, &self.t("ui_back")).clicked() {
                    self.navigate_back();
                }
                return;
            }
            SingleRawState::Failed(message) => {
                let message = message.clone();
                ui.label(egui::RichText::new(message).color(WARNING).size(13.0));
                if danger_button(ui, &self.t("ui_back")).clicked() {
                    self.navigate_back();
                }
                return;
            }
            SingleRawState::Ready(_) => {}
        }
        // Containing file + wrapper context, visible in
        // both modes (layout-stable lines above the toggle).
        let (containing, stale_note, occurrence_note, pak_note) = {
            let editor = self.single_raw_editor.as_ref().expect("ready checked");
            let SingleRawState::Ready(ready) = &editor.state else {
                return;
            };
            (
                ready.entry.location(),
                ready.stale_note.clone(),
                (ready.scoped.matches > 1).then(|| {
                    self.tf(
                        "ui_single_raw_occurrence",
                        &[
                            &(ready.scoped.occurrence + 1).to_string(),
                            &ready.scoped.matches.to_string(),
                        ],
                    )
                }),
                ready.entry.loose.is_none(),
            )
        };
        ui.label(
            egui::RichText::new(format!("{} {containing}", self.tr("ui_path")))
                .color(MUTED)
                .size(12.0),
        );
        if let Some(note) = stale_note {
            ui.label(egui::RichText::new(note).color(WARNING).size(12.0));
        }
        if let Some(note) = occurrence_note {
            ui.label(egui::RichText::new(note).color(MUTED).size(12.0));
        }
        ui.label(
            egui::RichText::new(self.t("ui_single_raw_context"))
                .color(MUTED)
                .size(12.0),
        );
        if pak_note {
            ui.label(
                egui::RichText::new(self.t("ui_single_raw_pak_note"))
                    .color(WARNING)
                    .size(12.0),
            );
        }
        ui.add_space(8.0);
        // Form | Text toggle, same contract as the other
        // editors: invalid text blocks switching back with
        // the text intact; switching alone never dirties.
        let (form_label, text_label) = (self.t("ui_edit_form"), self.t("ui_edit_text"));
        let text_mode = self.single_raw_editor.as_ref().is_some_and(|e| e.text_mode);
        if let Some(to_text) = form_text_toggle(ui, text_mode, &form_label, &text_label) {
            if to_text {
                if let Some(editor) = &mut self.single_raw_editor {
                    editor.text_mode = true;
                }
            } else if let Some(error) = self
                .single_raw_editor
                .as_ref()
                .and_then(|e| e.text_error().map(str::to_owned))
            {
                self.error(error);
            } else if let Some(editor) = &mut self.single_raw_editor {
                editor.text_mode = false;
            }
        }
        let text_mode = self.single_raw_editor.as_ref().is_some_and(|e| e.text_mode);
        if text_mode {
            let mut changed = false;
            card(ui, "", |ui| {
                if let Some(editor) = &mut self.single_raw_editor
                    && let SingleRawState::Ready(ready) = &mut editor.state
                {
                    changed = text_buffer_ui(
                        ui,
                        &mut ready.buffer,
                        ("single_raw_text", editor.generation),
                        28,
                        "Single-row XML",
                    );
                }
            });
            if changed && let Some(editor) = &mut self.single_raw_editor {
                editor.sync_from_text();
            }
        } else {
            self.single_raw_form_ui(ui);
        }
        self.single_raw_status_and_buttons(ui);
    }

    /// Form mode: the existing item attribute editor for a
    /// table row, key/value fields for a localization
    /// entry — scoped to this one row, with the wrapper
    /// header/footer shown as read-only context around it.
    fn single_raw_form_ui(&mut self, ui: &mut egui::Ui) {
        let (header_text, footer_text) = {
            let Some(editor) = &self.single_raw_editor else {
                return;
            };
            let SingleRawState::Ready(ready) = &editor.state else {
                return;
            };
            (ready.scoped.header.clone(), ready.scoped.footer.clone())
        };
        if !header_text.trim().is_empty() {
            ui.label(
                egui::RichText::new(header_text.trim_end())
                    .monospace()
                    .color(MUTED)
                    .size(12.0),
            );
        }
        let mut changed = false;
        let attrs_label = self.t("ui_attributes");
        let attribute_label = self.t("ui_attribute");
        card(ui, &attrs_label, |ui| {
            let Some(editor) = &mut self.single_raw_editor else {
                return;
            };
            let SingleRawState::Ready(ready) = &mut editor.state else {
                return;
            };
            match &mut ready.form {
                SingleRawForm::Item(item) => {
                    // Id is edited through its attribute
                    // below (renaming the row), like text
                    // mode; this line just names it. The
                    // anchor/occurrence splice still targets
                    // the opened row.
                    ui.label(format!("id ({}): {}", item.entry.id_key, item.id));
                    let scope = format!("single_raw:{}", item.path);
                    let mut remove_attr: Option<usize> = None;
                    for (i, attr) in item.attributes_mut().into_iter().flatten().enumerate() {
                        if ui
                            .push_id((&scope, i), |ui| attribute_editor(ui, attr))
                            .inner
                        {
                            changed = true;
                        }
                        if remove_button(ui) {
                            remove_attr = Some(i);
                        }
                        ui.separator();
                    }
                    if let Some(i) = remove_attr {
                        if let Some(attrs) = item.attributes_mut() {
                            attrs.remove(i);
                        }
                        changed = true;
                    }
                    if ui.button(format!("＋ {attribute_label}")).clicked() {
                        if let Some(attrs) = item.attributes_mut() {
                            attrs.push(Attribute::string("new_attribute", ""));
                        }
                        changed = true;
                    }
                }
                SingleRawForm::Lang { key, value } => {
                    ui.horizontal(|ui| {
                        ui.monospace(key.as_str());
                        if icon_small_button(ui, "❐", "Copy key") {
                            ui.ctx().copy_text(key.clone());
                        }
                    });
                    changed |= ui
                        .text_edit_singleline(key)
                        .accessible_name("Key".to_owned())
                        .changed();
                    changed |= ui
                        .add(
                            egui::TextEdit::multiline(value)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        )
                        .accessible_name("Value".to_owned())
                        .changed();
                }
            }
        });
        if !footer_text.trim().is_empty() {
            ui.label(
                egui::RichText::new(footer_text.trim_end())
                    .monospace()
                    .color(MUTED)
                    .size(12.0),
            );
        }
        if let Some(error) = self
            .single_raw_editor
            .as_ref()
            .and_then(|e| e.text_error().map(str::to_owned))
        {
            ui.label(egui::RichText::new(error).color(DANGER).size(12.0));
        }
        if changed && let Some(editor) = &mut self.single_raw_editor {
            // Keep item.id and its id attribute(s) in sync
            // the way text mode does (id from the XML).
            if let SingleRawState::Ready(ready) = &mut editor.state
                && let SingleRawForm::Item(item) = &mut ready.form
            {
                sync_item_id_attrs(item);
            }
            editor.sync_from_form();
        }
    }

    fn single_raw_status_and_buttons(&mut self, ui: &mut egui::Ui) {
        let dirty = self.single_raw_editor.as_ref().is_some_and(|e| e.dirty);
        let (can_undo, can_redo) = self.single_raw_editor.as_ref().map_or((false, false), |e| {
            let ok = e.text_error().is_none();
            (ok && e.history.can_undo(), ok && e.history.can_redo())
        });
        let (undo_label, redo_label, hint) = (
            self.tr("ui_undo"),
            self.tr("ui_redo"),
            self.tr("ui_undo_hint"),
        );
        let mut step = (false, false);
        ui.horizontal(|ui| {
            let (text, color) = if dirty {
                (self.t("ui_unsaved_changes"), WARNING)
            } else {
                (self.t("ui_no_pending_changes"), SUCCESS)
            };
            ui.label(egui::RichText::new(text).color(color).italics());
            step = undo_redo_buttons(
                ui,
                &undo_label,
                &redo_label,
                can_undo,
                can_redo,
                Some(&hint),
            );
        });
        if (step.0 || step.1)
            && let Some(editor) = &mut self.single_raw_editor
        {
            editor.history_step(step.0);
        }
        let mut action = SingleRawAction::None;
        ui.horizontal_wrapped(|ui| {
            if primary_button(ui, &self.t("ui_single_raw_save")).clicked() {
                action = SingleRawAction::Save;
            }
            if ui.button(self.t("ui_single_raw_save_as")).clicked() {
                action = SingleRawAction::SaveAs;
            }
            let mut clone_mod = self.single_raw_editor.as_ref().and_then(|e| e.clone_mod);
            self.mod_selector(ui, "single_raw_clone_mod", &mut clone_mod, false, None);
            if let Some(editor) = &mut self.single_raw_editor {
                editor.clone_mod = clone_mod;
            }
            if ui
                .add_enabled(
                    clone_mod.is_some(),
                    egui::Button::new(self.t("ui_single_raw_clone")),
                )
                .clicked()
            {
                action = SingleRawAction::Clone;
            }
            if danger_button(ui, &self.t("ui_back")).clicked() {
                action = SingleRawAction::Back;
            }
        });
        match action {
            SingleRawAction::None => {}
            SingleRawAction::Back => self.navigate_back(),
            SingleRawAction::Save => self.save_single_raw(),
            SingleRawAction::SaveAs => self.save_single_raw_as(),
            SingleRawAction::Clone => self.clone_single_raw(),
        }
    }

    /// Spliced containing-file bytes for the current
    /// scoped text, or a named refusal (invalid text,
    /// row vanished, typed/whole-file edits in the way).
    /// The containing file is re-read at save time, so the
    /// splice lands on the file as it is now.
    fn single_raw_spliced_bytes(&mut self) -> Option<Vec<u8>> {
        let editor = self.single_raw_editor.as_ref()?;
        if let Some(error) = editor.text_error().map(str::to_owned) {
            self.error(error);
            return None;
        }
        let SingleRawState::Ready(ready) = &editor.state else {
            return None;
        };
        // Unsaved whole-file raw edits for this file, or
        // unsaved typed-editor edits for this row, would
        // overwrite (or be overwritten by) this save:
        // refuse until one side is saved/discarded, like
        // the whole-file raw save guards.
        if self.files.dirty()
            && self
                .files
                .detail_entry
                .as_ref()
                .is_some_and(|d| d.same_location(&ready.entry))
        {
            self.warn(
                "Unsaved whole-file raw edits for this file — save or discard them \
                 before saving the single row."
                    .to_owned(),
            );
            return None;
        }
        if self.single_raw_typed_dirty() {
            self.warn(
                "Unsaved typed-editor edits for this row — save or discard them \
                 before saving the single row."
                    .to_owned(),
            );
            return None;
        }
        let bytes = match modforge_core::files::read_indexed(&ready.entry) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.error(e.to_string());
                return None;
            }
        };
        let result = match &editor.target {
            SingleRawTarget::Item { item, .. } => modforge_core::single_raw::splice_item(
                &bytes,
                &ready.anchor,
                ready.occurrence,
                &ready.buffer.text,
                item,
                &ready.scoped,
            ),
            SingleRawTarget::Lang { .. } => modforge_core::single_raw::splice_lang(
                &bytes,
                &ready.anchor,
                ready.occurrence,
                &ready.buffer.text,
                &ready.scoped,
            ),
        };
        match result {
            Ok(bytes) => Some(bytes),
            Err(e) => {
                self.error(e.0);
                None
            }
        }
    }

    fn single_raw_typed_dirty(&self) -> bool {
        let Some(editor) = &self.single_raw_editor else {
            return false;
        };
        match &editor.target {
            SingleRawTarget::Item { item, .. } => self.item_editor.as_ref().is_some_and(|e| {
                e.dirty
                    && e.item.entry.class == item.entry.class
                    && e.item.id == item.id
                    && e.item.path == item.path
            }),
            SingleRawTarget::Lang { key, language, .. } => {
                self.lang_editor.as_ref().is_some_and(|e| {
                    e.dirty
                        && e.language == *language
                        && e.entries.iter().any(|entry| &entry.key == key)
                })
            }
        }
    }

    /// Save in place (loose containing file): splice,
    /// write atomically, refresh the typed pool and
    /// re-select the row under its (possibly renamed)
    /// identity. Pak entries refuse with the save-as /
    /// clone route named, like whole-file raw.
    pub fn save_single_raw(&mut self) {
        let Some(editor) = &self.single_raw_editor else {
            return;
        };
        let SingleRawState::Ready(ready) = &editor.state else {
            return;
        };
        if !editor.dirty {
            return;
        }
        let Some(path) = ready.entry.loose.clone() else {
            self.warn_key("ui_single_raw_pak_note", &[]);
            return;
        };
        let entry = ready.entry.clone();
        let Some(bytes) = self.single_raw_spliced_bytes() else {
            return;
        };
        if let Err(e) = modforge_core::util::write_atomic(&path, &bytes) {
            self.error(format!("Cannot save {}: {e}", path.display()));
            return;
        }
        // Point the row-raw resolution at this row under
        // its new identity so the shared pool refresh
        // re-selects it (a rename included) instead of
        // clearing the selection.
        self.point_row_raw_at_single(&entry);
        self.refresh_single_raw_after_save(&bytes);
        self.success(format!("Saved {}", path.display()));
        self.after_raw_save(&entry);
    }

    /// After an in-place save: clean, and re-derive the
    /// anchor/occurrence/scoped context from the saved
    /// bytes under the (possibly renamed) identity — the
    /// saved row is the occurrence whose projection is
    /// the one just written, so a second save targets
    /// the same row even after a rename into duplicates.
    /// The buffer text stays as the user wrote it.
    fn refresh_single_raw_after_save(&mut self, saved_bytes: &[u8]) {
        let Some(editor) = &mut self.single_raw_editor else {
            return;
        };
        let SingleRawState::Ready(ready) = &mut editor.state else {
            return;
        };
        ready.original_text.clone_from(&ready.buffer.text);
        editor.dirty = false;
        let anchor = match &ready.form {
            SingleRawForm::Item(item) => modforge_core::row_anchor::RowAnchor::for_item(item),
            SingleRawForm::Lang { key, .. } => {
                modforge_core::row_anchor::RowAnchor::for_lang_key(key)
            }
        };
        let mut occurrence = 0;
        loop {
            match modforge_core::single_raw::extract_scoped(
                saved_bytes,
                &anchor,
                modforge_core::single_raw::Occurrence::Nth(occurrence),
            ) {
                Ok(scoped) => {
                    if scoped.matches == 1 || scoped.row_projection == ready.baseline_row {
                        ready.scoped = scoped;
                        ready.occurrence = modforge_core::single_raw::Occurrence::Nth(occurrence);
                        ready.anchor = anchor;
                        return;
                    }
                    occurrence += 1;
                }
                Err(_) => return,
            }
        }
    }

    fn point_row_raw_at_single(&mut self, entry: &modforge_core::files::IndexedFile) {
        let Some(editor) = &self.single_raw_editor else {
            return;
        };
        let SingleRawState::Ready(ready) = &editor.state else {
            return;
        };
        let (key, anchor) = match (&editor.target, &ready.form) {
            (SingleRawTarget::Item { source, .. }, SingleRawForm::Item(item)) => (
                crate::app::RowRawKey::item(BrowserKind::Items, *source, item),
                modforge_core::row_anchor::RowAnchor::for_item(item),
            ),
            (
                SingleRawTarget::Lang {
                    language, source, ..
                },
                SingleRawForm::Lang { key, .. },
            ) => (
                crate::app::RowRawKey::Lang {
                    source: *source,
                    language: *language,
                    key: key.clone(),
                },
                modforge_core::row_anchor::RowAnchor::for_lang_key(key),
            ),
            _ => return,
        };
        let mut state = crate::app::RowRawState::new(key, anchor);
        state.resolution = crate::app::RowRawResolution::Found(entry.clone());
        state.scroll_pending = false;
        self.browser.row_raw = Some(state);
    }

    fn save_single_raw_as(&mut self) {
        let Some(editor) = &self.single_raw_editor else {
            return;
        };
        let SingleRawState::Ready(ready) = &editor.state else {
            return;
        };
        let file_name = ready
            .entry
            .inner
            .rsplit('/')
            .next()
            .unwrap_or("file.xml")
            .to_owned();
        let entry = ready.entry.clone();
        // Validate/splice before the dialog, like
        // whole-file save-as: invalid text never opens it.
        let Some(bytes) = self.single_raw_spliced_bytes() else {
            return;
        };
        let Some(path) = rfd::FileDialog::new().set_file_name(&file_name).save_file() else {
            return;
        };
        let saved_in_place = entry.loose.as_deref() == Some(path.as_path());
        match modforge_core::util::write_atomic(&path, &bytes) {
            Ok(()) => {
                self.success(format!("Saved {}", path.display()));
                if saved_in_place {
                    self.point_row_raw_at_single(&entry);
                    self.refresh_single_raw_after_save(&bytes);
                    self.after_raw_save(&entry);
                }
            }
            Err(e) => self.error(format!("Cannot save {}: {e}", path.display())),
        }
    }

    fn clone_single_raw(&mut self) {
        let Some(editor) = &self.single_raw_editor else {
            return;
        };
        let Some(mod_index) = editor.clone_mod else {
            return;
        };
        let SingleRawState::Ready(ready) = &editor.state else {
            return;
        };
        let inner = ready.entry.inner.clone();
        let is_lang = matches!(editor.target, SingleRawTarget::Lang { .. });
        let Some(bytes) = self.single_raw_spliced_bytes() else {
            return;
        };
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let Some(m) = forge.mods.get(mod_index) else {
            return;
        };
        let mod_folder = modforge_core::paths::mod_folder(&forge.user_config.game_dir, &m.id);
        // Item tables live under Data/, localization
        // tables under Localization/ (the entry inner is
        // the table file name there).
        let base = if is_lang {
            modforge_core::paths::existing_child_ci(&mod_folder, "Localization")
        } else {
            modforge_core::paths::existing_child_ci(&mod_folder, "Data")
        };
        let done = format!("Cloned {inner} into mod {}", m.id);
        self.write_or_confirm(crate::pages::PendingFileWrite::single(
            base, inner, bytes, done,
        ));
    }

    // ── STORM page ────────────────────────────────────────────────────────

    pub fn storm_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_storm"));
        if self.storm_editor.is_none() {
            self.empty_editor(ui, "ui_no_item");
            return;
        }
        let mut save = false;
        ui.horizontal(|ui| {
            let Some(editor) = self.storm_editor.as_ref() else {
                return;
            };
            // Path is the label; the generated storm_<hex>
            // id is secondary (identity surfaces keep it).
            ui.label(
                egui::RichText::new(format!("Storm › {}", editor.item.display_label_ref()))
                    .strong()
                    .color(ACCENT),
            )
            .on_hover_text(format!("id {}", editor.item.id));
            ui.label(
                egui::RichText::new(format!(
                    "{} rules · {} tasks · {} selectors · {} operations",
                    editor.storm().rules.len(),
                    editor.storm().tasks.len(),
                    editor.storm().custom_selectors.len(),
                    editor.storm().custom_operations.len()
                ))
                .color(MUTED),
            );
            if ui
                .add_enabled(
                    editor.text.is_none(),
                    egui::Button::new(format!("＋ {}", self.t("ui_rule_new"))),
                )
                .clicked()
                && let Some(editor) = &mut self.storm_editor
            {
                let mut rule = StormRule::default();
                rule.set_attr("name", "new_rule");
                rule.selectors.push(XmlNode::new("selector"));
                rule.operations.push(XmlNode::new("operation"));
                editor.storm_mut().rules.push(rule);
                editor.selected = Some(editor.storm().rules.len() - 1);
                editor.dirty = true;
                editor.preview = None;
                let snapshot = editor.item.clone();
                editor
                    .history
                    .checkpoint(&snapshot, true, ModItem::same_content);
            }
            let label = format!("✎ {}", self.t("ui_save_to_mod"));
            let target = self.storm_editor.as_ref().and_then(|e| e.target_mod);
            let (target, clicked) = self.target_mod_toolbar(ui, "storm_target_mod", target, &label);
            if let Some(editor) = &mut self.storm_editor {
                editor.target_mod = target;
            }
            save = clicked;
            let (can_undo, can_redo) = self.storm_editor.as_ref().map_or((false, false), |e| {
                let ok = e.text_error().is_none();
                (ok && e.history.can_undo(), ok && e.history.can_redo())
            });
            let (undo_label, redo_label) = (self.tr("ui_undo"), self.tr("ui_redo"));
            let (do_undo, do_redo) =
                undo_redo_buttons(ui, &undo_label, &redo_label, can_undo, can_redo, None);
            if (do_undo || do_redo)
                && let Some(editor) = &mut self.storm_editor
            {
                let state = editor.history.step(do_undo);
                if let Some(item) = state {
                    editor.item = item;
                    editor.preview = None;
                    editor.dirty = !editor.item.same_content(&editor.original);
                    let rules = editor.storm().rules.len();
                    editor.selected = editor.selected.filter(|i| *i < rules);
                    if editor.text.is_some() {
                        let text = modforge_core::services::item_to_xml_text(&editor.item);
                        editor.text = Some(TextBuffer::new(text));
                    }
                }
            }
            if danger_button(ui, &self.t("ui_back")).clicked() {
                self.navigate_back();
            }
        });
        if save {
            self.save_storm_editor();
        }
        ui.add_space(8.0);
        let (form_label, text_label) = (self.t("ui_edit_form"), self.t("ui_edit_text"));
        let text_mode = self.storm_editor.as_ref().is_some_and(|e| e.text.is_some());
        if let Some(to_text) = form_text_toggle(ui, text_mode, &form_label, &text_label) {
            if to_text {
                if let Some(editor) = &mut self.storm_editor {
                    let text = modforge_core::services::item_to_xml_text(&editor.item);
                    editor.text = Some(TextBuffer::new(text));
                }
            } else if let Some(error) = self
                .storm_editor
                .as_ref()
                .and_then(|e| e.text_error().map(str::to_owned))
            {
                self.error(error);
            } else if let Some(editor) = &mut self.storm_editor {
                editor.text = None;
                editor.preview = None;
            }
        }
        if self.storm_editor.as_ref().is_some_and(|e| e.text.is_some()) {
            let mut text_changed = false;
            if let Some(editor) = &mut self.storm_editor {
                card(ui, "XML", |ui| {
                    if let Some(buffer) = &mut editor.text {
                        text_changed = text_buffer_ui(ui, buffer, "storm_text", 32, "STORM XML");
                    }
                });
                if text_changed {
                    editor.sync_from_text();
                }
            }
            return;
        }

        // category + common sources
        let mut changed = false;
        let category_label = self.t("ui_category");
        let delete_label = self.t("ui_delete_rule");
        if let Some(editor) = self.storm_editor.as_mut() {
            ui.horizontal(|ui| {
                ui.label(format!("{category_label}:"));
                let was_none = editor.storm().category.is_none();
                let cat = editor.storm_mut().category.get_or_insert_with(String::new);
                let edited = ui
                    .add(egui::TextEdit::singleline(cat).hint_text("Miscellaneous"))
                    .changed();
                if edited {
                    if editor
                        .storm()
                        .category
                        .as_deref()
                        .is_some_and(|c| c.trim().is_empty())
                    {
                        editor.storm_mut().category = None;
                    }
                    changed = true;
                } else if was_none {
                    editor.storm_mut().category = None;
                }
            });
            if !editor.storm().common_sources.is_empty() {
                ui.label(
                    egui::RichText::new(format!(
                        "common: {}",
                        editor.storm().common_sources.join(", ")
                    ))
                    .color(MUTED)
                    .size(12.0),
                );
            }
        }

        ui.horizontal_top(|ui| {
            // rule list
            ui.vertical(|ui| {
                ui.set_width((self.page_width * 0.26).clamp(300.0, 480.0));
                vscroll_min("storm_rules", 320.0, self.page_list_height(210.0)).show(ui, |ui| {
                    let Some(editor) = self.storm_editor.as_mut() else {
                        return;
                    };
                    for i in 0..editor.storm().rules.len() {
                        let rule = &editor.storm().rules[i];
                        let name = rule.name().unwrap_or("(unnamed)");
                        let label = format!(
                            "{name}\n{}s · {}o{}",
                            rule.selectors.len(),
                            rule.operations.len(),
                            match rule.comment() {
                                None => String::new(),
                                Some(comment) => format!("  // {comment}"),
                            }
                        );
                        let selected = editor.selected == Some(i);
                        let resp = ui.selectable_label(selected, label);
                        if resp.clicked() {
                            editor.selected = Some(i);
                        }
                        resp.context_menu(|ui| {
                            if ui.button(&delete_label).clicked() {
                                editor.selected = Some(i);
                                ui.close();
                            }
                        });
                    }
                });
            });
            ui.separator();
            ui.vertical(|ui| {
                changed |= self.storm_rule_detail(ui);
            });
        });
        if changed && let Some(editor) = &mut self.storm_editor {
            editor.dirty = !editor.item.same_content(&editor.original);
            editor.preview = None;
            let snapshot = editor.item.clone();
            editor
                .history
                .checkpoint(&snapshot, false, ModItem::same_content);
        }
        if let Some(editor) = &mut self.storm_editor
            && editor.preview.is_none()
        {
            editor.preview = Some(editor.storm().serialize());
        }
        // XML preview
        card(ui, "XML", |ui| {
            let Some(editor) = self.storm_editor.as_ref() else {
                return;
            };
            // min height is the floor when the page layout squeezes
            // the area (default 64 = 4-5 lines); reserving ~12 is fine
            vscroll_min("storm_xml", 180.0, self.page_list_height(430.0)).show(ui, |ui| {
                ui.label(
                    egui::RichText::new(editor.preview.as_deref().unwrap_or_default())
                        .monospace()
                        .size(12.0),
                );
            });
        });
    }

    fn storm_rule_detail(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let Some(selected) = self.storm_editor.as_ref().and_then(|e| e.selected) else {
            ui.colored_label(MUTED, self.t("ui_select_item"));
            return false;
        };
        if self
            .storm_editor
            .as_ref()
            .is_none_or(|e| selected >= e.storm().rules.len())
        {
            return false;
        }
        if let Some(editor) = self.storm_editor.as_mut() {
            let rule = &mut editor.storm_mut().rules[selected];
            for key in ["name", "comment", "mode"] {
                ui.horizontal(|ui| {
                    ui.label(format!("{key}:"));
                    if let Some((_, value)) = rule.attrs.iter_mut().find(|(name, _)| name == key) {
                        changed |= ui.text_edit_singleline(value).changed();
                    } else {
                        let mut value = String::new();
                        if ui.text_edit_singleline(&mut value).changed() {
                            rule.set_attr(key, &value);
                            changed = true;
                        }
                    }
                });
            }
            // other rule attributes
            let mut remove: Option<usize> = None;
            for (i, (name, value)) in rule.attrs.iter_mut().enumerate() {
                if ["name", "comment", "mode"].contains(&name.as_str()) {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.colored_label(MUTED, format!("{name}:"));
                    changed |= ui.text_edit_singleline(value).changed();
                    if remove_button(ui) {
                        remove = Some(i);
                    }
                });
            }
            changed |= apply_removal(&mut rule.attrs, remove);
            if ui.small_button("＋ attribute").clicked() {
                rule.attrs.push(("new_attr".to_owned(), String::new()));
                changed = true;
            }
            for (title, salt, nodes, tag) in [
                ("Conditions", "selectors", &mut rule.selectors, "selector"),
                (
                    "Operations",
                    "operations",
                    &mut rule.operations,
                    "operation",
                ),
            ] {
                ui.add_space(6.0);
                section_label(ui, title);
                // Scope by rule index, same reason as the item
                // editor: collapsing-header state keys on the ui
                // id, so unscoped trees would share open state.
                if ui
                    .push_id(("storm-rule", selected, salt), |ui| {
                        node_list_editor(ui, nodes, tag)
                    })
                    .inner
                {
                    changed = true;
                }
            }
        }
        ui.add_space(8.0);
        if danger_button(ui, &self.t("ui_delete_rule")).clicked() {
            let name = self
                .storm_editor
                .as_ref()
                .and_then(|e| e.storm().rules.get(selected))
                .and_then(|rule| rule.name())
                .unwrap_or_default()
                .to_owned();
            let title = self.t("ui_confirm_delete");
            self.confirm(title, name, ConfirmAction::DeleteStormRule(selected));
        }
        changed
    }

    fn save_storm_editor(&mut self) {
        let Some(editor) = &self.storm_editor else {
            return;
        };
        if let Some(error) = editor.text_error().map(str::to_owned) {
            self.error(error);
            return;
        }
        // validate + normalize rule names like the Java wizard
        let mut storm = editor.storm().clone();
        for rule in &mut storm.rules {
            let raw = rule.name().unwrap_or_default().trim().to_owned();
            if raw.is_empty() || !valid_rule_name(&raw) {
                self.error(format!("Invalid rule name: '{raw}'"));
                return;
            }
            rule.set_attr("name", &raw.replace(' ', "_").to_lowercase());
            if rule.selectors.is_empty() || rule.operations.is_empty() {
                self.error(format!(
                    "Rule '{}' needs at least one selector and one operation",
                    rule.name().unwrap_or_default()
                ));
                return;
            }
        }
        let Some(target) = editor.target_mod else {
            self.warn_key("ui_select_mod_first", &[]);
            return;
        };
        if let Some(e) = &mut self.storm_editor {
            *e.storm_mut() = storm;
            e.dirty = false;
            e.original.clone_from(&e.item);
            e.preview = None;
            // Save normalizes rule names; resync the text
            // buffer so it cannot reintroduce the old ones.
            if e.text.is_some() {
                let text = modforge_core::services::item_to_xml_text(&e.item);
                e.text = Some(TextBuffer::new(text));
            }
        }
        if !self.ensure_mod_loaded_sync(target) {
            return;
        }
        let Some(item) = self.storm_editor.as_ref().map(|e| e.item.clone()) else {
            return;
        };
        if let Some(m) = self.forge.as_mut().and_then(|f| f.mods.get_mut(target)) {
            match m.items.iter_mut().find(|i| *i == &item) {
                Some(slot) => *slot = item,
                None => m.items.push(item),
            }
        }
        self.mark_unexported(target);
        self.success_key("ui_item_changes_saved", &[]);
    }
}

fn remove_button(ui: &mut egui::Ui) -> bool {
    icon_small_button(ui, "✕", "Remove")
}

fn apply_removal<T>(items: &mut Vec<T>, remove: Option<usize>) -> bool {
    remove.is_some_and(|i| {
        items.remove(i);
        true
    })
}

/// Replace the item equal to `key` in `items`, or push `item`.
fn upsert_item(items: &mut Vec<ModItem>, key: &ModItem, item: ModItem) {
    if let Some(slot) = items.iter_mut().find(|i| *i == key) {
        *slot = item;
    } else {
        items.push(item);
    }
}

fn valid_rule_name(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && name[1..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ')
}

/// One attribute row; returns true when edited.
fn attribute_editor(ui: &mut egui::Ui, attr: &mut Attribute) -> bool {
    let mut changed = false;
    let info = field_info(attr.name);
    ui.horizontal_top(|ui| {
        let label = info.label_or(attr.name);
        let label_id = ui
            .allocate_ui_with_layout(
                egui::vec2(210.0, 20.0),
                egui::Layout::left_to_right(egui::Align::TOP),
                |ui| {
                    let label = ui.strong(label);
                    match info.help {
                        None => label.on_hover_text(attr.name),
                        Some(help) => label.on_hover_text(format!("{} — {help}", attr.name)),
                    }
                    .id
                },
            )
            .inner;
        match &mut attr.value {
            AttrValue::Bool(b) => {
                changed |= ui.checkbox(b, "").labelled_by(label_id).changed();
            }
            AttrValue::Double(d) => {
                let mut shown = *d / info.scale;
                if ui
                    .add(egui::DragValue::new(&mut shown).speed(0.5))
                    .labelled_by(label_id)
                    .changed()
                {
                    *d = shown * info.scale;
                    changed = true;
                }
                if let Some(unit) = info.unit {
                    ui.colored_label(MUTED, unit);
                }
            }
            AttrValue::Enum {
                type_name: enum_name,
                constant,
                value,
            } => {
                if let Some(values) = enum_values(enum_name) {
                    // Row label already printed at the left.
                    let combo = egui::ComboBox::from_id_salt(("enum", &attr.name))
                        .selected_text(format!("[{value}] {constant}"))
                        .show_ui(ui, |ui| {
                            for entry in values {
                                if ui
                                    .selectable_label(
                                        entry.value == *value,
                                        format!("[{}] {}", entry.value, entry.name),
                                    )
                                    .clicked()
                                {
                                    *constant = entry.name;
                                    *value = entry.value;
                                    changed = true;
                                }
                            }
                        });
                    combo.response.labelled_by(label_id);
                } else {
                    ui.label(format!("[{value}] {constant}"));
                }
            }
            AttrValue::List(items, _sep) => {
                let mut text = items.join(" ");
                if ui
                    .add(
                        egui::TextEdit::multiline(&mut text)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(label_id)
                    .changed()
                {
                    *items = text
                        .split([',', ' ', '\n'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                    changed = true;
                }
            }
            AttrValue::BuffParams(params) => {
                ui.vertical(|ui| {
                    changed |= removable_list(
                        ui,
                        params,
                        false,
                        false,
                        Some(("＋ Add param", false, || BuffParam::Op {
                            key: "strength".to_owned(),
                            op: modforge_core::model::BuffOp::Add,
                            value: 0.0,
                        })),
                        |ui, _, param| buff_param_editor(ui, param),
                    );
                });
            }
            AttrValue::Str(s) | AttrValue::Uuid(s) => {
                // As wide as the editor allows: values range from
                // one word to full name lists / paths / sentences.
                let width = ui.available_width().max(120.0);
                changed |= if s.chars().count() > 90 {
                    ui.add(
                        egui::TextEdit::multiline(s)
                            .desired_rows(3)
                            .desired_width(width),
                    )
                } else {
                    ui.add(egui::TextEdit::singleline(s).desired_width(width))
                }
                .labelled_by(label_id)
                .changed();
            }
            AttrValue::XmlNode(node) => {
                ui.vertical(|ui| {
                    if node.children.is_empty() && node.text.trim().is_empty() {
                        // Leaf reference element (ClothingPresetRef,
                        // PresetItem, …): edit its fields directly —
                        // Name is the target, the rest are parameters.
                        for (name, value) in &mut node.attrs {
                            ui.horizontal(|ui| {
                                let field_label = ui.label(
                                    egui::RichText::new(format!("{name}:"))
                                        .color(MUTED)
                                        .size(12.0),
                                );
                                changed |= ui
                                    .add(
                                        egui::TextEdit::singleline(value)
                                            .desired_width(ui.available_width().max(120.0)),
                                    )
                                    .labelled_by(field_label.id)
                                    .changed();
                            });
                        }
                    } else {
                        changed |= xml_node_editor(ui, node);
                    }
                });
            }
        }
    });
    changed
}

fn buff_param_editor(ui: &mut egui::Ui, param: &mut BuffParam) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= ui
            .add(egui::TextEdit::singleline(param.key_mut()).desired_width(150.0))
            .changed();
        // searchable stat picker: filter by the typed key text
        let stat_label = ui.label("Stat");
        egui::ComboBox::from_id_salt(("buffstat", param.key()))
            .selected_text("▾")
            .width(36.0)
            .show_ui(ui, |ui| {
                let needle = param.key();
                let matches: Vec<_> = BUFF_PARAMS
                    .iter()
                    .filter(|info| {
                        needle.is_empty()
                            || modforge_core::util::contains_ignore_case(info.key, needle)
                            || modforge_core::util::contains_ignore_case(info.display_name, needle)
                    })
                    .take(80)
                    .collect();
                for info in matches {
                    if ui
                        .selectable_label(
                            param.key() == info.key,
                            format!("{} ({})", info.display_name, info.key),
                        )
                        .on_hover_text(info.description)
                        .clicked()
                    {
                        info.key.clone_into(param.key_mut());
                        changed = true;
                    }
                }
            })
            .response
            .labelled_by(stat_label.id);
        if let Some(name) = param.display_name() {
            ui.label(egui::RichText::new(name).color(MUTED).size(12.0));
        }
        let current_op = if let BuffParam::Op { op, .. } = param {
            Some(*op)
        } else {
            None
        };
        let op_label = ui.label("Op");
        egui::ComboBox::from_id_salt(("buffop", param.key()))
            .selected_text(match current_op {
                Some(op) => op.as_char().to_string(),
                None => "flag".to_owned(),
            })
            .width(52.0)
            .show_ui(ui, |ui| {
                for op in modforge_core::model::BuffOp::ALL {
                    if ui
                        .selectable_label(current_op == Some(op), op.as_char().to_string())
                        .clicked()
                    {
                        match param {
                            BuffParam::Op { op: slot, .. } => *slot = op,
                            BuffParam::Flag(text) => {
                                let key = std::mem::take(text);
                                *param = BuffParam::Op {
                                    key,
                                    op,
                                    value: 0.0,
                                };
                            }
                        }
                        changed = true;
                    }
                }
                if ui.selectable_label(current_op.is_none(), "flag").clicked()
                    && let BuffParam::Op { key, .. } = param
                {
                    let key = std::mem::take(key);
                    *param = BuffParam::Flag(key);
                    changed = true;
                }
            })
            .response
            .labelled_by(op_label.id);
        if let BuffParam::Op { value, .. } = param {
            changed |= ui.add(egui::DragValue::new(value).speed(0.5)).changed();
        }
    });
    changed
}

/// Recursive XML node editor (tree items, STORM selectors/operations).
/// Callers place this inside horizontal layouts, and `ui.indent` panics
/// there ("You can only indent vertical layouts"), so the whole editor
/// runs inside its own vertical layout.
///
/// Nodes with children are collapsible, and large trees start closed:
/// a ClothingMaterial `Material` node can contain hundreds of nested
/// materials, and expanding every node into text fields each frame is
/// both unreadable and slow. The header uses the bounded summary, so
/// the shape of the tree is visible without opening it.
///
/// Callers must scope the ui id per tree (`ui.push_id(...)`): header
/// open state keys on it, and the in-tree path alone (`root/0/…`)
/// would collide between sibling trees.
fn xml_node_editor(ui: &mut egui::Ui, node: &mut XmlNode) -> bool {
    xml_node_editor_at(ui, node, "root")
}

fn xml_node_editor_at(ui: &mut egui::Ui, node: &mut XmlNode, path: &str) -> bool {
    let mut changed = false;
    ui.vertical(|ui| {
        if node.children.is_empty() {
            changed |= xml_node_editor_inner(ui, node, path);
        } else {
            let default_open = node.descendant_count_capped(8) <= 8;
            egui::CollapsingHeader::new(node.summary())
                .id_salt(("xmlnode", path))
                .default_open(default_open)
                .show(ui, |ui| {
                    changed |= xml_node_editor_inner(ui, node, path);
                });
        }
    });
    changed
}

fn xml_node_editor_inner(ui: &mut egui::Ui, node: &mut XmlNode, path: &str) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(MUTED, "<");
        changed |= ui
            .add(egui::TextEdit::singleline(&mut node.tag).desired_width(150.0))
            .changed();
        changed |= removable_list(
            ui,
            &mut node.attrs,
            false,
            false,
            Some(("＋ attr", true, || ("new_attr".to_owned(), String::new()))),
            |ui, _, (name, value)| {
                let mut row_changed = ui
                    .add(egui::TextEdit::singleline(name).desired_width(110.0))
                    .changed();
                ui.label("=");
                row_changed |= ui
                    .add(egui::TextEdit::singleline(value).desired_width(150.0))
                    .changed();
                row_changed
            },
        );
        ui.colored_label(MUTED, ">");
    });
    if node.children.is_empty() {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("text:").color(MUTED).size(12.0));
            changed |= ui
                .add(egui::TextEdit::singleline(&mut node.text).desired_width(300.0))
                .changed();
        });
    }
    ui.indent(("xmlnode-children", path), |ui| {
        changed |= removable_list(
            ui,
            &mut node.children,
            true,
            false,
            Some(("＋ child", true, || XmlNode::new("node"))),
            |ui, i, child| xml_node_editor_at(ui, child, &format!("{path}/{i}")),
        );
    });
    changed
}

fn node_list_editor(ui: &mut egui::Ui, nodes: &mut Vec<XmlNode>, default_tag: &str) -> bool {
    let add_label = format!("＋ {default_tag}");
    removable_list(
        ui,
        nodes,
        true,
        true,
        Some((&add_label, false, || XmlNode::new(default_tag))),
        |ui, i, node| {
            ui.vertical(|ui| xml_node_editor_at(ui, node, &format!("{default_tag}/{i}")))
                .inner
        },
    )
}

#[cfg(test)]
mod history_tests;
