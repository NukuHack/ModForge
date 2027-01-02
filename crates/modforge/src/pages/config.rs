//! config page.

use super::{
    card, cfg, cfg_badge, cfg_badge_if, cfg_comment_field, cfg_doc_hash, cfg_duplicate_badge,
    cfg_format_number, cfg_line_has_issue, cfg_line_matches, cfg_numeric_step, cfg_text_field,
    combo_value, copy_button, filled_frame, fnv_hash, form_text_toggle, mod_folder, muted_label,
    muted_small, page_header, pick_file, primary_button, radio_pair, search_field,
    small_hover_button, text_buffer_ui, undo_redo_buttons, vscroll, vscroll_min, warning_line, App,
    ConfigCache, ConfigCatalogEntry, ConfigDuplicateDecision, ConfigPresence, PathBuf, TextBuffer,
    ACCENT, CFG_RED, MUTED, SUCCESS, TEXT, TITLEBAR, WARNING,
};

/// Config page state (`PageCtx` for one page): the open
/// document and everything the page derives or remembers
/// about it, grouped out of `App`'s flat field list.
/// Defaults match the old `App::blank` initializers
/// exactly (`add_comments` starts on).
pub struct ConfigPageCtx {
    pub doc: Option<cfg::CfgDocument>,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    /// Text-mode buffer; cfg text always parses (unknown
    /// lines stay raw), so no error state.
    pub text: Option<TextBuffer>,
    /// Rendered cfg as loaded/last saved, for text-mode
    /// derived dirty.
    pub saved_text: Option<String>,
    pub history: crate::editors::History<cfg::CfgDocument>,
    pub search: String,
    pub catalog_search: String,
    /// None = all categories (was the magic string "All").
    pub catalog_category: Option<&'static str>,
    pub selected: Option<usize>,
    pub selected_catalog: Option<String>,
    pub issues_only: bool,
    pub duplicates_only: bool,
    pub add_comments: bool,
    pub dump: Vec<cfg::DumpedCvar>,
    pub dump_path: Option<PathBuf>,
    pub merge_open: bool,
    pub merge_decisions: std::collections::HashMap<String, ConfigDuplicateDecision>,
    pub merge_expanded: std::collections::HashSet<usize>,
    pub cache: ConfigCache,
}

impl Default for ConfigPageCtx {
    fn default() -> Self {
        ConfigPageCtx {
            doc: None,
            path: None,
            dirty: false,
            text: None,
            saved_text: None,
            history: crate::editors::History::default(),
            search: String::new(),
            catalog_search: String::new(),
            catalog_category: None,
            selected: None,
            selected_catalog: None,
            issues_only: false,
            duplicates_only: false,
            add_comments: true,
            dump: Vec::new(),
            dump_path: None,
            merge_open: false,
            merge_decisions: Default::default(),
            merge_expanded: Default::default(),
            cache: Default::default(),
        }
    }
}

impl App {
    /// Refresh analysis/summary/active/commented caches if the
    /// document changed since last frame.
    pub(super) fn config_snapshot(&mut self) {
        let hash = self.config.doc.as_ref().map(cfg_doc_hash);
        if self.config.cache.hash == hash {
            return;
        }
        // Reset doc-derived caches; catalog/categories are keyed by
        // the dump hash, not the document, so they survive.
        let cache = &mut self.config.cache;
        *cache = ConfigCache {
            hash,
            catalog_key: cache.catalog_key.take(),
            categories_key: cache.categories_key,
            dump_hash: cache.dump_hash,
            categories: std::mem::take(&mut cache.categories),
            entries: std::mem::take(&mut cache.entries),
            ..Default::default()
        };
        let Some(doc) = &self.config.doc else {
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
        self.config.cache.summary = summary;
        // Commented keys from the analysis pass, plus the
        // raw-line fallback for semicolon settings inside block
        // comments (analysis only parses those as plain settings).
        self.config.cache.commented = doc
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
        self.config.cache.active_counts = doc.active_key_counts();
        self.config.cache.analysis = analysis;
    }

    pub(super) fn ensure_config_filtered(&mut self) {
        self.config_snapshot();
        if self.config.cache.filtered_key.as_ref().is_some_and(|key| {
            key.0 == self.config.search
                && key.1 == self.config.issues_only
                && key.2 == self.config.duplicates_only
        }) {
            return;
        }
        let search = self.config.search.to_ascii_lowercase();
        let analysis = &self.config.cache.analysis;
        let filtered: Vec<usize> = match &self.config.doc {
            Some(doc) => doc
                .lines
                .iter()
                .enumerate()
                .filter(|(i, line)| {
                    let a = &analysis[*i];
                    if self.config.duplicates_only && !a.duplicate.is_duplicate() {
                        return false;
                    }
                    if self.config.issues_only && !cfg_line_has_issue(line, a) {
                        return false;
                    }
                    search.is_empty() || cfg_line_matches(line, a, &search)
                })
                .map(|(i, _)| i)
                .collect(),
            None => Vec::new(),
        };
        self.config.cache.filtered_key = Some((
            self.config.search.clone(),
            self.config.issues_only,
            self.config.duplicates_only,
        ));
        self.config.cache.filtered = filtered;
    }

    pub(super) fn ensure_config_groups(&mut self) {
        self.config_snapshot();
        if self.config.cache.groups.is_none() {
            self.config.cache.groups = Some(
                self.config
                    .doc
                    .as_ref()
                    .map(cfg::CfgDocument::duplicate_groups)
                    .unwrap_or_default(),
            );
        }
    }

    /// Dump hash, computed once per imported dump (categories +
    /// catalog each hashed the whole dump every frame). The
    /// dump only changes on import/clear, which reset
    /// `dump_hash` in the cache.
    pub(super) fn config_dump_hash(&mut self) -> u64 {
        if let Some(hash) = self.config.cache.dump_hash {
            return hash;
        }
        let hash = fnv_hash(self.config.dump.iter().flat_map(|d| {
            [
                d.name.as_bytes(),
                d.value().unwrap_or_default().as_bytes(),
                if d.is_command() { &b"c"[..] } else { &b"v"[..] },
            ]
        }));
        self.config.cache.dump_hash = Some(hash);
        hash
    }

    pub(super) fn ensure_config_categories(&mut self) {
        let dump_hash = self.config_dump_hash();
        if self.config.cache.categories_key == dump_hash && !self.config.cache.categories.is_empty()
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
        for dump in &self.config.dump {
            push(cfg::cvar_category(&dump.name));
        }
        drop(push);
        categories.sort_unstable();
        self.config.cache.categories_key = dump_hash;
        self.config.cache.categories = categories;
    }

    pub(super) fn ensure_config_catalog_entries(&mut self) {
        let dump_hash = self.config_dump_hash();
        if self.config.cache.catalog_key.as_ref().is_some_and(|key| {
            key.0 == self.config.catalog_search
                && key.1 == self.config.catalog_category
                && key.2 == dump_hash
        }) {
            return;
        }
        let search = self.config.catalog_search.to_ascii_lowercase();
        let category_filter = self.config.catalog_category;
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
        for dump in &self.config.dump {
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
        self.config.cache.catalog_key = Some((
            self.config.catalog_search.clone(),
            self.config.catalog_category,
            dump_hash,
        ));
        self.config.cache.entries = entries;
    }

    /// `system.cfg` is parsed read-only: view/search cvars,
    /// no edit/save (the game owns it; tweaks go in user.cfg).
    pub(super) fn config_readonly(&self) -> bool {
        self.config.path.as_deref().is_some_and(cfg::is_system_cfg)
    }

    pub(super) fn config_page(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            &self.t("ui_config"),
            "Edit game and mod .cfg files; button edits are undoable.",
        );
        ui.horizontal_wrapped(|ui| {
            for name in ["user.cfg", "autoexec.cfg", "system.cfg"] {
                let label = if name == "system.cfg" {
                    format!("Game {name} (read-only)")
                } else {
                    format!("Game {name}")
                };
                if ui.button(label).clicked() {
                    let path = self.forge.as_ref().and_then(|f| {
                        (!f.user_config.game_dir.trim().is_empty()).then(|| {
                            modforge_core::paths::existing_child_ci(
                                &PathBuf::from(&f.user_config.game_dir),
                                name,
                            )
                        })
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
            if let Some(label) = current_mod_label
                && ui.button(label).clicked()
            {
                let path = self.edit_mod.and_then(|index| {
                    self.forge.as_ref().and_then(|f| {
                        (!f.user_config.game_dir.trim().is_empty()).then(|| {
                            modforge_core::paths::existing_child_ci(
                                &mod_folder(&f.user_config.game_dir, &f.mods[index].id),
                                "mod.cfg",
                            )
                        })
                    })
                });
                match path {
                    Some(path) => self.open_config(path),
                    None => self.warn_key("ui_loadout_no_gamedir", &[]),
                }
            }
            if ui.button("Open .cfg file…").clicked()
                && let Some(file) = pick_file("Config", &["cfg"])
            {
                self.open_config(file);
            }
            if ui
                .button("Load cvar dump…")
                .on_hover_text(
                    "Import consolecommandsandvars.txt from the game's DumpCommandsVars command. \
                     This adds every cvar/command from your exact game build, with flags.",
                )
                .clicked()
                && let Some(file) = pick_file("Cvar dump", &["txt", "cfg"])
            {
                // A real dump is ~1 MB; refuse a wrong-file pick
                // (a pak, a log) instead of stalling the frame
                // reading and parsing it whole.
                let too_big = std::fs::metadata(&file).is_ok_and(|m| m.len() > 16 * 1024 * 1024);
                if too_big {
                    self.error(
                        "Cvar dump is larger than 16 MiB; that is not a DumpCommandsVars file"
                            .to_owned(),
                    );
                } else {
                    match std::fs::read_to_string(&file) {
                        Ok(text) => {
                            self.config.dump = cfg::parse_cvar_dump(&text);
                            self.config.cache.dump_hash = None;
                            let count = self.config.dump.len();
                            self.config.dump_path = Some(file);
                            self.success(format!("Loaded {count} cvars/commands from dump"));
                        }
                        Err(e) => self.error(format!("Cannot read dump: {e}")),
                    }
                }
            }
            if self.config.doc.is_some() && !self.config_readonly() {
                if primary_button(ui, "Save").clicked() {
                    self.save_config();
                }
                let (can_undo, can_redo) = (
                    self.config.history.can_undo(),
                    self.config.history.can_redo(),
                );
                let (undo_label, redo_label) = (self.tr("ui_undo"), self.tr("ui_redo"));
                let (do_undo, do_redo) =
                    undo_redo_buttons(ui, &undo_label, &redo_label, can_undo, can_redo, None);
                if do_undo || do_redo {
                    let state = self.config.history.step(do_undo);
                    if let Some(doc) = state {
                        self.config.dirty = self
                            .config
                            .saved_text
                            .as_ref()
                            .is_none_or(|saved| doc.to_string() != *saved);
                        if self.config.text.is_some() {
                            self.config.text = Some(TextBuffer::new(doc.to_string()));
                        }
                        self.config.doc = Some(doc);
                        self.config_reset_selection();
                    }
                }
            }
            if self.config.doc.is_some() {
                let reload_label = if self.config.dirty {
                    "Reload / discard"
                } else {
                    "Reload"
                };
                if ui.button(reload_label).clicked()
                    && let Some(path) = self.config.path.take()
                {
                    self.config.doc = Some(cfg::CfgDocument::load(&path));
                    self.config.path = Some(path);
                    self.config.dirty = false;
                    self.config.text = None;
                    self.config.saved_text = self.config.doc.as_ref().map(ToString::to_string);
                    if let Some(doc) = &self.config.doc {
                        self.config.history = crate::editors::History::new(doc.clone());
                    }
                    self.config_reset_selection();
                }
            }
        });
        muted_small(ui, "Documented values are states with documented meanings. Suggested values/ranges are \
                 editing guidance, not hard engine limits: an undocumented value may be accepted, \
                 ignored or clamped by game code. Duplicate active keys are red; the last assignment wins.");
        if self.config.path.is_none() {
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
                self.config
                    .path
                    .as_ref()
                    .map_or_else(|| "<no file>".to_owned(), |p| p.display().to_string()),
                if self.config_readonly() {
                    "  (read-only — view/search only; put tweaks in user.cfg)"
                } else if self.config.dirty {
                    "  (unsaved)"
                } else {
                    ""
                }
            ))
            .color(if self.config.dirty { WARNING } else { MUTED })
            .size(12.0),
        );
        if let Some(doc) = &self.config.doc {
            if !self.config_readonly() {
                warning_line(ui, "Edited save", &doc.lossy_warnings());
            }
        } else {
            return;
        }
        // Form | Text: whole-cfg text editing. cfg text
        // always parses (unknown lines stay raw), the
        // original-bytes snapshot survives, and
        // system.cfg stays read-only in both modes.
        let (form_label, text_label) = (self.t("ui_edit_form"), self.t("ui_edit_text"));
        if let Some(to_text) =
            form_text_toggle(ui, self.config.text.is_some(), &form_label, &text_label)
        {
            if to_text {
                if let Some(doc) = &self.config.doc {
                    self.config.text = Some(TextBuffer::new(doc.to_string()));
                }
            } else {
                self.config.text = None;
            }
        }
        if self.config.text.is_some() {
            let readonly = self.config_readonly();
            let mut text_changed = false;
            ui.add_enabled_ui(!readonly, |ui| {
                if let Some(buffer) = &mut self.config.text {
                    text_changed = text_buffer_ui(ui, buffer, "config_text", 36, "Config text");
                }
            });
            if text_changed {
                let text = self
                    .config
                    .text
                    .as_ref()
                    .map(|b| b.text.clone())
                    .unwrap_or_default();
                if let Some(doc) = &mut self.config.doc {
                    doc.replace_text(&text);
                    self.config.dirty = self
                        .config
                        .saved_text
                        .as_ref()
                        .is_none_or(|saved| doc.to_string() != *saved);
                    let snapshot = doc.clone();
                    self.config
                        .history
                        .checkpoint(&snapshot, false, |a, b| a == b);
                }
            }
            return;
        }
        self.config_snapshot();
        let summary = self.config.cache.summary.clone();
        let line_count = self.config.doc.as_ref().map_or(0, |d| d.lines.len());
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
                if !self.config_readonly()
                    && ui
                    .button(if self.config.merge_open {
                        "Hide duplicate merge"
                    } else {
                        "Merge duplicates…"
                    })
                    .on_hover_text(
                        "Git-diff style merge: pick the surviving line/value per key, with context",
                    )
                    .clicked()
                {
                    self.config.merge_open = !self.config.merge_open;
                }
                if !self.config_readonly()
                    && ui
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
            if let Some(dump_path) = &self.config.dump_path {
                cfg_badge(
                    ui,
                    &format!(
                        "dump: {} entries ({})",
                        self.config.dump.len(),
                        dump_path.display()
                    ),
                    SUCCESS,
                );
            }
        });
        if self.config.merge_open && !self.config_readonly() {
            // Take the groups out: merge needs &mut self, so a plain
            // borrow of the cache cannot span it. Restored unless a
            // doc edit refreshed the cache in the meantime (snapshot
            // reset also drops stale groups on the next ensure).
            self.ensure_config_groups();
            let groups = self.config.cache.groups.take().unwrap_or_default();
            if let Some(mut doc) = self.config.doc.take() {
                self.config_duplicate_merge(ui, &mut doc, &groups);
                self.config.doc = Some(doc);
            }
            if self.config.cache.groups.is_none() {
                self.config.cache.groups = Some(groups);
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Filter file:");
            search_field(
                ui,
                &mut self.config.search,
                "key, value, comment, description…",
                320.0,
                Some("config_search"),
            );
            ui.checkbox(&mut self.config.issues_only, "Issues only");
            ui.checkbox(&mut self.config.duplicates_only, "Duplicates only");
            if !self.config_readonly() {
                ui.checkbox(
                    &mut self.config.add_comments,
                    "Add explanation comments from catalog",
                );
            }
        });

        self.ensure_config_filtered();
        // Disjoint plain borrows: filtered/analysis read the cache
        // while rows edit config_doc in place; actions are deferred.
        let filtered: &[usize] = &self.config.cache.filtered;
        let analysis: &[cfg::CfgLineAnalysis] = &self.config.cache.analysis;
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
        let selected = self.config.selected;
        let editable = !self.config_readonly();
        let config_list_height = self.page_list_height(330.0);
        if let Some(doc) = &mut self.config.doc {
            vscroll_min("config_lines", 320.0, config_list_height)
                .show_rows(ui, 30.0, filtered.len(), |ui, range| {
                    // Uniform rows: every line kind gets the same
                    // outer width, field span and fixed actions
                    // column (badges/buttons right-aligned, ✕
                    // always at the right edge). Widths derive
                    // once from the scroll content width, never
                    // from per-row available_width inside the row.
                    let widths = config_row_widths(
                        ui.available_width(),
                        ui.spacing().item_spacing.x,
                    );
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
                        filled_frame(fill, 4.0, (4, 2)).show(ui, |ui| {
                            ui.set_width(widths.inner);
                            ui.set_min_height(22.0);
                            ui.horizontal(|ui| {
                                if ui
                                    .add_sized(
                                        [44.0, 20.0],
                                        egui::Button::new(format!("{}", i + 1)).small(),
                                    )
                                    .on_hover_text("Show details")
                                    .clicked()
                                {
                                    action = Some(RowAction::Select(i));
                                }
                                ui.horizontal(|ui| {
                                    ui.set_width(widths.fields);
                                    match line {
                                        cfg::CfgLine::Setting {
                                            key,
                                            value,
                                            comment,
                                        } => {
                                            let key_color = if a.duplicate.is_duplicate() {
                                                CFG_RED
                                            } else if cfg::cvar_info(key).is_none() {
                                                WARNING
                                            } else {
                                                TEXT
                                            };
                                            if cfg_text_field(ui, key, widths.key, key_color, editable) {
                                                changed = true;
                                                action = Some(RowAction::Select(i));
                                            }
                                            ui.add_sized([12.0, 20.0], egui::Label::new("="));
                                            let value_color =
                                                if a.empty_value { WARNING } else { TEXT };
                                            if cfg_text_field(ui, value, widths.value, value_color, editable)
                                            {
                                                changed = true;
                                                action = Some(RowAction::Select(i));
                                            }
                                            if cfg_comment_field(ui, comment, widths.comment, editable) {
                                                changed = true;
                                            }
                                        }
                                        cfg::CfgLine::Bind {
                                            key,
                                            command,
                                            comment,
                                        } => {
                                            if cfg_text_field(ui, key, widths.key, TEXT, editable) {
                                                changed = true;
                                                action = Some(RowAction::Select(i));
                                            }
                                            // Command takes the value +
                                            // "=" span; comment column
                                            // stays aligned.
                                            if cfg_text_field(ui, command, widths.command, TEXT, editable) {
                                                changed = true;
                                                action = Some(RowAction::Select(i));
                                            }
                                            if cfg_comment_field(ui, comment, widths.comment, editable) {
                                                changed = true;
                                            }
                                        }
                                        cfg::CfgLine::Raw(text) => {
                                            let color = if a.commented_key.is_some() {
                                                WARNING
                                            } else {
                                                MUTED
                                            };
                                            // Raw/commented lines span
                                            // the whole field area, no
                                            // longer than a setting row.
                                            if cfg_text_field(ui, text, widths.fields, color, editable) {
                                                changed = true;
                                                action = Some(RowAction::Select(i));
                                            }
                                        }
                                    }
                                });
                                // Fixed actions column, right-aligned:
                                // first added sits at the right edge.
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.set_width(widths.actions);
                                        if editable && small_hover_button(ui, "✕", "Delete line") {
                                            action = Some(RowAction::Remove(i));
                                        }
                                        match line {
                                            cfg::CfgLine::Setting { .. }
                                            | cfg::CfgLine::Bind { .. } => {
                                                if editable && small_hover_button(ui, ";", "Comment out") {
                                                    action = Some(RowAction::CommentOut(i));
                                                }
                                            }
                                            cfg::CfgLine::Raw(_) => {
                                                if editable
                                                    && a.commented_key.is_some()
                                                    && small_hover_button(ui, "Enable", "Enable this setting (block-commented lines get an active copy after the block)")
                                                {
                                                    action = Some(RowAction::Enable(i));
                                                }
                                            }
                                        }
                                        match line {
                                            cfg::CfgLine::Setting { .. } => {
                                                if a.empty_value {
                                                    cfg_badge(ui, "empty", WARNING);
                                                }
                                                cfg_duplicate_badge(ui, a);
                                            }
                                            cfg::CfgLine::Bind { .. } => {
                                                cfg_badge(ui, "bind", ACCENT);
                                            }
                                            cfg::CfgLine::Raw(_) => {
                                                if a.commented_key.is_some() {
                                                    cfg_badge(ui, "commented", WARNING);
                                                }
                                                if a.in_block_comment {
                                                    cfg_badge(ui, "block comment", MUTED);
                                                }
                                            }
                                        }
                                    },
                                );
                            });
                        });
                    }
                });
        }
        if changed {
            self.config_checkpoint(false);
        }
        match action {
            Some(RowAction::Select(i)) => {
                self.config.selected = Some(i);
                self.config.selected_catalog = None;
            }
            Some(RowAction::Remove(i)) => {
                if self.config_edit(|doc| {
                    i < doc.lines.len() && {
                        doc.lines.remove(i);
                        true
                    }
                }) {
                    self.config.selected = None;
                }
            }
            Some(RowAction::CommentOut(i)) => {
                if self.config_edit(|doc| doc.comment_out(i)) {
                    self.config.selected = Some(i);
                }
            }
            Some(RowAction::Enable(i)) if self.config_edit(|doc| doc.enable_commented(i)) => {
                self.config.selected = Some(i);
                self.config.selected_catalog = None;
            }
            Some(RowAction::Enable(_)) | None => {}
        }
        if editable {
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
        }
        self.config_details(ui);
        self.config_catalog(ui);
    }

    /// Git-diff style duplicate merge: one hunk per duplicated key,
    /// only the competing lines shown (plus ±2 context lines on
    /// demand), pick the survivor/value/placement, delete or comment
    /// out the rest. Same-value groups are obvious and apply in bulk.
    pub(super) fn config_duplicate_merge(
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
            let decision = self.config.merge_decisions.entry(lower).or_insert_with(|| {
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
                self.config
                    .merge_decisions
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
                    let Some(decision) = self.config.merge_decisions.get_mut(&lower) else {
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
                                        self.config.merge_expanded.contains(&occurrence.index);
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
                                            self.config.merge_expanded.remove(&occurrence.index);
                                        } else {
                                            self.config.merge_expanded.insert(occurrence.index);
                                        }
                                    }
                                });
                                if self.config.merge_expanded.contains(&occurrence.index) {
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
                    self.config
                        .merge_decisions
                        .get(&group.key.to_ascii_lowercase())
                        .is_some_and(|decision| decision.explicit)
                })
                .map(|group| group.key.as_str())
                .collect(),
            Some(MergeAction::Close) => {
                self.config.merge_open = false;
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
                self.config
                    .merge_decisions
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
                let Some(decision) = self.config.merge_decisions.get(&key.to_ascii_lowercase())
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
                self.config.dirty = true;
                self.config.history.checkpoint(doc, true, |a, b| a == b);
                self.config.selected = None;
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
    pub(super) fn config_presence(&mut self, key: &str) -> Option<ConfigPresence> {
        self.config.doc.as_ref()?;
        self.config_snapshot();
        let lower = key.to_ascii_lowercase();
        Some(ConfigPresence {
            present: self.config.cache.active_counts.contains_key(&lower),
            commented: self.config.cache.commented.contains(&lower),
        })
    }

    pub(super) fn config_details(&mut self, ui: &mut egui::Ui) {
        if let Some(key) = self.config.selected_catalog.take() {
            let presence = if self.config.doc.is_none() {
                None
            } else {
                self.config_presence(&key)
            };
            self.config_catalog_details(ui, &key, presence);
            if self.config.selected_catalog.is_none() {
                self.config.selected_catalog = Some(key);
            }
            return;
        }
        let selected = self.config.selected;
        let line_count = self.config.doc.as_ref().map_or(0, |d| d.lines.len());
        let Some(index) = selected.filter(|i| *i < line_count) else {
            muted_label(ui, "Select a line number or a catalog entry for details.");
            return;
        };
        self.config_snapshot();
        // Clone the one selected line, not the doc. Take the
        // analysis out: the card needs &mut self, so a plain borrow
        // of the cache cannot span it; restored below unless a doc
        // edit refreshed the cache in the meantime.
        let analysis = std::mem::take(&mut self.config.cache.analysis);
        let (Some(a), Some(line)) = (
            analysis.get(index),
            self.config
                .doc
                .as_ref()
                .and_then(|doc| doc.lines.get(index))
                .cloned(),
        ) else {
            if self.config.cache.analysis.is_empty() {
                self.config.cache.analysis = analysis;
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
                if let Some(command_key) = command.split_whitespace().next()
                    && cfg::cvar_info(command_key).is_some()
                {
                    ui.separator();
                    let presence = self.config_presence(command_key);
                    self.config_cvar_details(ui, command_key, None, presence);
                }
                ui.horizontal(|ui| {
                    copy_button(ui, "Copy bind", &format!("bind {key} {command}"));
                    if !self.config_readonly() && ui.button("Comment out").clicked() {
                        self.config_edit(|doc| doc.comment_out(index));
                    }
                });
            }
            cfg::CfgLine::Raw(text) => {
                if let Some(key) = &a.commented_key {
                    self.config_cvar_details(ui, key, Some((index, "", a)), None);
                    if !self.config_readonly() && ui.button("Enable commented setting").clicked() {
                        self.config_edit(|doc| doc.enable_commented(index));
                    }
                } else {
                    muted_label(ui, text.as_str());
                    if !self.config_readonly() {
                        ui.label("Comment/raw line. It is preserved exactly on save.");
                    }
                }
            }
        });
        if self.config.cache.analysis.is_empty() {
            self.config.cache.analysis = analysis;
        }
    }

    pub(super) fn config_catalog_details(
        &mut self,
        ui: &mut egui::Ui,
        key: &str,
        presence: Option<ConfigPresence>,
    ) {
        card(ui, "Catalog details", |ui| {
            self.config_cvar_details(ui, key, None, presence);
        });
    }

    pub(super) fn config_dump_entry(&self, key: &str) -> Option<&cfg::DumpedCvar> {
        self.config
            .dump
            .iter()
            .find(|d| d.name.eq_ignore_ascii_case(key))
    }

    pub(super) fn config_cvar_details(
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
                ui.add_enabled_ui(!self.config_readonly(), |ui| {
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
                            if let Some(default) = &info.default_value
                                && ui.button(format!("Default ({default})")).clicked()
                            {
                                self.config_set_line_value(index, default);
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
                });
                ui.horizontal_wrapped(|ui| {
                    copy_button(ui, "Copy key", key);
                    copy_button(ui, "Copy value", value);
                    copy_button(ui, "Copy line", &format!("{key}={value}"));
                    if !self.config_readonly()
                        && a.duplicate.is_duplicate()
                        && ui.button("Clear duplicates for this key").clicked()
                    {
                        self.config_clear_duplicates();
                    }
                    if !self.config_readonly() && ui.button("Comment out").clicked() {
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
                } else if !self.config_readonly() && ui.button("Add to file").clicked() {
                    self.config_add_catalog_entry(key);
                }
                copy_button(ui, "Copy key", key);
            });
        }
    }

    pub(crate) fn config_set_line_value(&mut self, index: usize, value: &str) {
        self.config_edit(|doc| match doc.lines.get_mut(index) {
            Some(cfg::CfgLine::Setting { value: v, .. }) if v != value => {
                value.clone_into(v);
                true
            }
            _ => false,
        });
    }

    pub(super) fn config_jump_to_key(&mut self, key: &str) {
        let Some(doc) = &self.config.doc else {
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
            self.config.selected = Some(index);
            self.config.selected_catalog = None;
            self.config.search.clear();
            self.config.issues_only = false;
            self.config.duplicates_only = false;
        }
    }

    pub(super) fn config_add_catalog_entry(&mut self, key: &str) {
        if self.config_readonly() {
            return;
        }
        let info = cfg::cvar_info(key);
        let dump = self
            .config_dump_entry(key)
            .map(|d| (d.is_command(), d.value().map(str::to_owned)));
        let Some(doc) = &mut self.config.doc else {
            self.warn("Open a cfg file first".to_owned());
            return;
        };
        if doc.get(key).is_some() {
            self.warn(format!("{key} is already in the file"));
            return;
        }
        if dump.as_ref().is_some_and(|d| d.0) && info.is_none() {
            if self.config.add_comments {
                doc.lines.push(cfg::CfgLine::Raw(format!(
                    "; {key}: console command from imported dump"
                )));
            }
            doc.lines.push(cfg::CfgLine::Raw(key.to_owned()));
        } else {
            let value = info.map_or_else(
                || dump.and_then(|d| d.1).unwrap_or_default(),
                cfg::CvarInfo::add_value,
            );
            if self.config.add_comments {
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
        self.config.selected = Some(doc.lines.len() - 1);
        self.config.selected_catalog = None;
        self.config_checkpoint(true);
    }

    pub(super) fn config_catalog(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        page_header(
            ui,
            "Cvar catalog",
            "Bundled cvar details; load a dump for your exact game build.",
        );
        muted_small(ui, "Bundled English details cover every configurable key in cleanup.cfg plus modding cvars. \
                 Load a DumpCommandsVars dump for every cvar/command in your exact game build. \
                 Entries already active in the file are red.");
        self.ensure_config_categories();
        // Disjoint plain borrows: categories read the cache while
        // the search/category/dump fields edit in place.
        let categories: &[&'static str] = &self.config.cache.categories;
        let catalog_search = &mut self.config.catalog_search;
        let catalog_category = &mut self.config.catalog_category;
        let config_dump = &mut self.config.dump;
        let config_dump_path = &mut self.config.dump_path;
        let dump_hash = &mut self.config.cache.dump_hash;
        ui.horizontal_wrapped(|ui| {
            ui.label("Search catalog:");
            search_field(
                ui,
                catalog_search,
                "key, category, description…",
                320.0,
                Some("config_catalog_search"),
            );
            combo_value(
                ui,
                "config_catalog_category",
                "Category",
                catalog_category.unwrap_or("All"),
                catalog_category,
                std::iter::once((None, "All")).chain(categories.iter().map(|c| (Some(*c), *c))),
            );
            if !config_dump.is_empty() && ui.button("Clear dump").clicked() {
                config_dump.clear();
                *config_dump_path = None;
                *dump_hash = None;
            }
        });

        self.ensure_config_catalog_entries();
        muted_small(
            ui,
            format!("{} catalog entries", self.config.cache.entries.len()),
        );
        self.config_snapshot();
        // Plain borrows; row actions are deferred past the closure.
        let entries: &[ConfigCatalogEntry] = &self.config.cache.entries;
        let active_counts = &self.config.cache.active_counts;
        let commented_keys = &self.config.cache.commented;
        #[derive(Clone)]
        enum CatalogAction {
            Details(String),
            Add(String),
            Jump(String),
        }
        let mut action: Option<CatalogAction> = None;
        let selected_catalog = &self.config.selected_catalog;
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
                                if !self.config_readonly()
                                    && ui.small_button("Add active").clicked()
                                {
                                    action =
                                        Some(CatalogAction::Add(entry.key.clone().into_owned()));
                                }
                            } else if self.config.doc.is_some() && !self.config_readonly() {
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
                self.config.selected_catalog = Some(key);
                self.config.selected = None;
            }
            Some(CatalogAction::Add(key)) => self.config_add_catalog_entry(&key),
            Some(CatalogAction::Jump(key)) => self.config_jump_to_key(&key),
            None => {}
        }
    }

    pub(crate) fn config_clear_duplicates(&mut self) {
        let mut removed = 0;
        self.config_edit(|doc| {
            removed = doc.remove_earlier_duplicates();
            removed > 0
        });
        if removed > 0 {
            self.config.selected = None;
            self.success(format!("Removed {removed} duplicate lines"));
        }
    }

    pub(super) fn config_clear_merge(&mut self) {
        self.config.merge_decisions.clear();
        self.config.merge_expanded.clear();
    }

    pub(super) fn config_reset_selection(&mut self) {
        self.config.selected = None;
        self.config.selected_catalog = None;
        self.config_clear_merge();
    }

    /// Record the current document in undo history and mark
    /// dirty. Every mutation goes through here (or
    /// `config_edit`): button edits used to skip history, so
    /// delete/comment-out/add were not undoable. `force` is
    /// for structural/button edits; text typing coalesces.
    pub(super) fn config_checkpoint(&mut self, force: bool) {
        if self.config_readonly() {
            return;
        }
        if let Some(doc) = &self.config.doc {
            let snapshot = doc.clone();
            self.config
                .history
                .checkpoint(&snapshot, force, |a, b| a == b);
            self.config.dirty = true;
        }
    }

    /// Apply an edit to the open cfg document; when the edit
    /// reports it changed something, checkpoint it as one
    /// undo step and return true.
    pub(crate) fn config_edit(&mut self, edit: impl FnOnce(&mut cfg::CfgDocument) -> bool) -> bool {
        if self.config_readonly() {
            return false;
        }
        let changed = self.config.doc.as_mut().is_some_and(edit);
        if changed {
            self.config_checkpoint(true);
        }
        changed
    }

    pub(crate) fn config_push_line(&mut self, line: cfg::CfgLine) {
        if self.config_edit(|doc| {
            doc.lines.push(line);
            true
        }) && let Some(doc) = &self.config.doc
        {
            self.config.selected = Some(doc.lines.len() - 1);
        }
    }

    pub(super) fn open_config(&mut self, path: PathBuf) {
        // No same-path exemption: re-opening the current
        // file discards unsaved edits just like another file.
        if self.config.dirty {
            self.warn(
                "Unsaved cfg changes: save them, or Reload / discard before opening a file."
                    .to_owned(),
            );
            return;
        }
        self.config.doc = Some(cfg::CfgDocument::load(&path));
        self.config.path = Some(path);
        self.config.dirty = false;
        self.config.text = None;
        self.config.saved_text = self.config.doc.as_ref().map(ToString::to_string);
        if let Some(doc) = &self.config.doc {
            self.config.history = crate::editors::History::new(doc.clone());
        }
        self.config_reset_selection();
    }

    pub(crate) fn save_config(&mut self) {
        if self.config_readonly() {
            self.warn(
                "system.cfg is read-only in ModForge; put tweaks in user.cfg instead.".to_owned(),
            );
            return;
        }
        let (Some(doc), Some(path)) = (&self.config.doc, &self.config.path) else {
            return;
        };
        let lossy = if doc.is_unedited() {
            Vec::new()
        } else {
            doc.lossy_warnings()
        };
        match doc.save(path) {
            Ok(()) => {
                self.config.dirty = false;
                self.config.saved_text = Some(doc.to_string());
                self.success(super::EntrySave::saved_message(path, &lossy));
            }
            Err(e) => self.error(format!("Save failed: {e}")),
        }
    }
}

/// Column widths for one config editor row. Every line kind
/// (setting/bind/raw) shares the same inner width, field span
/// and actions column, so rows are uniform: a commented-out
/// variable (raw) is no wider than a setting, and ✕ always
/// sits at the same right edge.
struct ConfigRowWidths {
    inner: f32,
    fields: f32,
    key: f32,
    value: f32,
    command: f32,
    comment: f32,
    actions: f32,
}

fn config_row_widths(row_width: f32, spacing: f32) -> ConfigRowWidths {
    // Frame inner margin is (4, 2); line-number button is 44.
    let inner = (row_width - 8.0).max(320.0);
    let actions = 270.0f32.min(inner * 0.34);
    let fields = (inner - 44.0 - actions - spacing * 2.0).max(160.0);
    let key = fields * 0.34;
    let value = fields * 0.20;
    // Setting: key + "=" (12) + value + comment + 3 spacings.
    let comment = (fields - key - value - 12.0 - spacing * 3.0).max(40.0);
    // Bind: key + command + comment + 2 spacings, same span.
    let command = (fields - key - comment - spacing * 2.0).max(40.0);
    ConfigRowWidths {
        inner,
        fields,
        key,
        value,
        command,
        comment,
        actions,
    }
}

#[cfg(test)]
mod config_row_tests;
