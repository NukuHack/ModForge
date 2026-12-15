//! Item, localization and STORM editors.
//!
//! Functionality port of the Swing edit pages, with their known bugs fixed:
//! nested XML edits actually save, invalid UUIDs abort the save instead of
//! toasting success, STORM "Save to Mod" actually saves, language switching
//! does not silently discard edits.

use crate::app::{App, ConfirmAction, Modal, Page, ACCENT, DANGER, MUTED, SUCCESS, WARNING};
use crate::pages::{card, danger_button, header, primary_button};
use indexmap::IndexMap;
use modforge_core::catalog::field_info;
use modforge_core::data_tables::BUFF_PARAMS;
use modforge_core::language::Language;
use modforge_core::model::{enum_values, AttrValue, Attribute, BuffParam, ModItem};
use modforge_core::storm::{Storm, StormRule};
use modforge_core::xml::XmlNode;

// ── Item editor ───────────────────────────────────────────────────────────

pub struct ItemEditor {
    pub item: ModItem,
    /// Draft path prefix: interned into the item only on focus loss, so
    /// typing doesn't leak every intermediate string into the pool.
    pub prefix_draft: String,
    original: ModItem,
    pub source: Option<usize>,
    pub target_mod: Option<usize>,
    pub dirty: bool,
}

pub struct LangEditor {
    pub entries: Vec<LangEntry>,
    pub language: Language,
    pub target_mod: Option<usize>,
    pub dirty: bool,
}

#[derive(Clone)]
pub struct LangEntry {
    pub attr: Option<String>,
    pub key: String,
    pub value: String,
}

pub struct StormEditor {
    /// The item's body *is* the storm being edited — one source of truth.
    pub item: ModItem,
    pub target_mod: Option<usize>,
    pub selected: Option<usize>,
    pub dirty: bool,
}

impl StormEditor {
    pub const fn storm(&self) -> &Storm {
        self.item.storm().unwrap()
    }
    pub const fn storm_mut(&mut self) -> &mut Storm {
        self.item.storm_mut().unwrap()
    }
}

impl App {
    pub fn open_item_editor(&mut self, item: ModItem, source: Option<usize>) {
        if item.is_storm() {
            self.storm_editor = Some(StormEditor {
                item,
                target_mod: source,
                selected: Some(0),
                dirty: false,
            });
            self.navigate(Page::Storm);
            return;
        }
        self.item_editor = Some(ItemEditor {
            prefix_draft: item.path_prefix().to_owned(),
            original: item.clone(),
            item,
            source,
            target_mod: source,
            dirty: false,
        });
        self.navigate(Page::ItemEdit);
    }

    pub fn open_lang_editor_item(&mut self, item: &ModItem) {
        let language = self.lang_choice;
        let entries = item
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
            entries,
            language,
            target_mod: self.lang_source.or(self.item_source),
            dirty: false,
        });
        self.navigate(Page::LangEdit);
    }

    pub fn open_lang_editor_standalone(&mut self, key: String, value: String) {
        self.lang_editor = Some(LangEditor {
            entries: vec![LangEntry {
                attr: None,
                key,
                value,
            }],
            language: self.lang_choice,
            target_mod: self.lang_source,
            dirty: false,
        });
        self.navigate(Page::LangEdit);
    }

    /// Mod maps first (any loaded mod), then base game.
    fn lookup_local(&self, lang: Language, key: &str) -> Option<String> {
        let forge = self.forge.as_ref()?;
        for m in &forge.mods {
            if let Some(v) = m.localizations.get(&lang).and_then(|map| map.get(key)) {
                return Some(v.clone());
            }
        }
        forge
            .game
            .localizations
            .get(&lang)
            .and_then(|map| map.get(key))
            .cloned()
    }

    // ── Item edit page ────────────────────────────────────────────────────

    pub fn item_edit_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_item_edit"));
        if self.item_editor.is_none() {
            ui.label(self.t("ui_no_item"));
            if ui.button(self.t("ui_back")).clicked() {
                self.navigate_back();
            }
            return;
        }
        // toolbar
        let mut add_to_mod = false;
        ui.horizontal(|ui| {
            ui.label(self.t("ui_target_mod"));
            let mut target = self.item_editor.as_ref().unwrap().target_mod;
            self.mod_selector(ui, "item_target_mod", &mut target, false);
            self.item_editor.as_mut().unwrap().target_mod = target;
            if primary_button(ui, &self.t("ui_add_to_mod")).clicked() {
                add_to_mod = true;
            }
        });
        if add_to_mod {
            self.item_editor_add_to_mod();
        }
        ui.add_space(8.0);

        let labels = [
            self.t("ui_path_prefix"),
            self.t("ui_clear_prefix"),
            self.t("ui_copy_prefix"),
            self.t("ui_id"),
            self.t("ui_generate_id"),
            self.t("ui_copy_id"),
            self.t("ui_attributes"),
            self.t("ui_attribute"),
            self.t("ui_live_preview"),
        ];
        let editor = self.item_editor.as_mut().unwrap();
        let mut changed = false;
        card(ui, "", |ui| {
            ui.horizontal(|ui| {
                ui.label(&labels[0]);
                let resp = ui.text_edit_singleline(&mut editor.prefix_draft);
                if resp.lost_focus() {
                    let prefix = editor.prefix_draft.trim().to_owned();
                    if prefix != editor.item.path_prefix() {
                        if prefix.is_empty() {
                            editor.item.remove_path_prefix();
                        } else {
                            editor.item.set_path_prefix(&prefix);
                        }
                        changed = true;
                    }
                    editor.prefix_draft = prefix;
                }
                if ui.button(&labels[1]).clicked() {
                    editor.prefix_draft.clear();
                    if !editor.item.path_prefix().is_empty() {
                        editor.item.remove_path_prefix();
                        changed = true;
                    }
                }
                if ui.button(&labels[2]).clicked() {
                    ui.ctx().copy_text(editor.item.path_prefix().to_owned());
                }
            });
            ui.horizontal(|ui| {
                ui.label(format!("{} ({})", labels[3], editor.item.entry.id_key));
                if ui.text_edit_singleline(&mut editor.item.id).changed() {
                    changed = true;
                }
                if ui.button(&labels[4]).clicked() {
                    editor.item.id = uuid_like();
                    changed = true;
                }
                if ui.button(&labels[5]).clicked() {
                    ui.ctx().copy_text(editor.item.id.clone());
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
        card(ui, &labels[6], |ui| {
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
                    if ui.small_button("✕").clicked() {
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
        if changed {
            editor.dirty = true;
        }

        // live preview
        card(ui, &labels[8], |ui| {
            ui.label(
                egui::RichText::new(editor.item.details())
                    .monospace()
                    .size(12.0),
            );
        });

        self.edit_status_and_buttons(ui, true);
    }

    fn edit_status_and_buttons(&mut self, ui: &mut egui::Ui, item: bool) {
        let dirty = if item {
            self.item_editor.as_ref().is_some_and(|e| e.dirty)
        } else {
            self.lang_editor.as_ref().is_some_and(|e| e.dirty)
        };
        ui.horizontal(|ui| {
            let (text, color) = if dirty {
                (self.t("ui_unsaved_changes"), WARNING)
            } else {
                (self.t("ui_no_pending_changes"), SUCCESS)
            };
            ui.label(egui::RichText::new(text).color(color).italics());
        });
        ui.horizontal(|ui| {
            if primary_button(ui, &self.t("ui_save_changes")).clicked() {
                if item {
                    self.save_item_editor();
                } else {
                    self.save_lang_editor(false);
                }
            }
            if danger_button(ui, &self.t("ui_back")).clicked() {
                self.navigate_back();
            }
        });
    }

    fn validate_editor_item(&mut self, item: &ModItem) -> bool {
        if item.id.trim().is_empty() {
            let msg = self.t("ui_no_item");
            self.error(msg);
            return false;
        }
        for attr in item.attributes() {
            if let AttrValue::Uuid(v) = &attr.value {
                if !v.is_empty() && !is_uuid(v) {
                    self.error(format!("{}: '{v}' is not a valid UUID", attr.name));
                    return false;
                }
            }
        }
        true
    }

    fn save_item_editor(&mut self) {
        let Some(editor) = &self.item_editor else {
            return;
        };
        let item = editor.item.clone();
        let source = editor.source;
        let original = editor.original.clone();
        if !self.validate_editor_item(&item) {
            return;
        }
        match source {
            Some(mod_index) => {
                if let Some(m) = self.forge.as_mut().and_then(|f| f.mods.get_mut(mod_index)) {
                    if let Some(slot) = m.items.iter_mut().find(|i| **i == original) {
                        *slot = item.clone();
                    } else {
                        m.items.push(item.clone());
                    }
                }
                if let Some(e) = &mut self.item_editor {
                    e.original = item;
                    e.dirty = false;
                }
                self.mark_unexported(mod_index);
                let msg = self.t("ui_item_changes_saved");
                self.success(msg);
            }
            None => {
                // base-game item: saving means putting the edited copy in a mod
                self.item_editor_add_to_mod();
            }
        }
    }

    fn item_editor_add_to_mod(&mut self) {
        let Some(editor) = &self.item_editor else {
            return;
        };
        let Some(target) = editor.target_mod else {
            let msg = self.t("ui_select_mod_first");
            self.warn(msg);
            return;
        };
        let item = editor.item.clone();
        if !self.validate_editor_item(&item) {
            return;
        }
        self.add_item_to_mod(&item, target);
        if let Some(e) = &mut self.item_editor {
            e.dirty = false;
            e.source = Some(target);
            e.original = e.item.clone();
        }
    }

    // ── Lang edit page ────────────────────────────────────────────────────

    pub fn lang_edit_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_localization_edit"));
        if self.lang_editor.is_none() {
            ui.label(self.t("ui_local_not_found"));
            if ui.button(self.t("ui_back")).clicked() {
                self.navigate_back();
            }
            return;
        }
        let mut add_to_mod = false;
        ui.horizontal(|ui| {
            ui.label(self.t("ui_lang"));
            let current = self.lang_editor.as_ref().unwrap().language;
            let mut chosen = current;
            egui::ComboBox::from_id_salt("lang_edit_lang")
                .selected_text(chosen.display_name())
                .show_ui(ui, |ui| {
                    for lang in Language::valid() {
                        ui.selectable_value(&mut chosen, lang, lang.display_name());
                    }
                });
            if chosen != current {
                if self.lang_editor.as_ref().unwrap().dirty {
                    // Java silently discarded edits here; refuse instead.
                    let msg = self.t("ui_unsaved_changes");
                    self.warn(msg);
                } else {
                    let keys: Vec<String> = self
                        .lang_editor
                        .as_ref()
                        .unwrap()
                        .entries
                        .iter()
                        .map(|e| e.key.clone())
                        .collect();
                    let values: Vec<String> = keys
                        .iter()
                        .map(|k| self.lookup_local(chosen, k).unwrap_or_default())
                        .collect();
                    let editor = self.lang_editor.as_mut().unwrap();
                    editor.language = chosen;
                    for (entry, value) in editor.entries.iter_mut().zip(values) {
                        entry.value = value;
                    }
                    self.lang_choice = chosen;
                }
            }
            ui.label(self.t("ui_target_mod"));
            let mut target = self.lang_editor.as_ref().unwrap().target_mod;
            self.mod_selector(ui, "lang_target_mod", &mut target, false);
            self.lang_editor.as_mut().unwrap().target_mod = target;
            if primary_button(ui, &self.t("ui_add_to_mod")).clicked() {
                add_to_mod = true;
            }
        });
        if add_to_mod {
            self.save_lang_editor(true);
        }
        ui.add_space(8.0);
        if self.lang_editor.as_ref().unwrap().entries.is_empty() {
            ui.label(self.t("ui_local_not_found"));
        }
        let mut changed = false;
        let editor = self.lang_editor.as_mut().unwrap();
        for entry in &mut editor.entries {
            card(ui, "", |ui| {
                if let Some(attr) = &entry.attr {
                    ui.label(egui::RichText::new(attr).color(ACCENT).strong());
                }
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&entry.key).monospace());
                    if ui.small_button("❐").clicked() {
                        ui.ctx().copy_text(entry.key.clone());
                    }
                });
                if ui
                    .add(
                        egui::TextEdit::multiline(&mut entry.value)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    changed = true;
                }
            });
        }
        if changed {
            self.lang_editor.as_mut().unwrap().dirty = true;
        }
        self.edit_status_and_buttons(ui, false);
    }

    fn save_lang_editor(&mut self, _add: bool) {
        let Some(editor) = &self.lang_editor else {
            return;
        };
        if editor.entries.is_empty() {
            let msg = self.t("ui_no_entries_to_add");
            self.warn(msg);
            return;
        }
        let Some(target) = editor.target_mod else {
            let msg = self.t("ui_select_mod_first");
            self.warn(msg);
            return;
        };
        let language = editor.language;
        let entries: IndexMap<String, String> = editor
            .entries
            .iter()
            .map(|e| (e.key.clone(), e.value.clone()))
            .collect();
        let count = entries.len();
        let saved = if let Some(m) = self.forge.as_mut().and_then(|f| f.mods.get_mut(target)) {
            m.add_local(language, entries);
            true
        } else {
            false
        };
        if !saved {
            let msg = self.t("ui_select_mod_first");
            self.warn(msg);
            return;
        }
        if let Some(e) = &mut self.lang_editor {
            e.dirty = false;
        }
        self.mark_unexported(target);
        let msg = self.tf("ui_entries_added", &[&count.to_string()]);
        self.success(msg);
    }

    // ── STORM page ────────────────────────────────────────────────────────

    pub fn storm_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_storm"));
        if self.storm_editor.is_none() {
            ui.label(self.t("ui_no_item"));
            if ui.button(self.t("ui_back")).clicked() {
                self.navigate_back();
            }
            return;
        }
        let mut save = false;
        ui.horizontal(|ui| {
            let editor = self.storm_editor.as_ref().unwrap();
            ui.label(
                egui::RichText::new(format!("Storm › {}", editor.item.id))
                    .strong()
                    .color(ACCENT),
            );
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
            if ui.button(format!("＋ {}", self.t("ui_rule_new"))).clicked() {
                let editor = self.storm_editor.as_mut().unwrap();
                let mut rule = StormRule::default();
                rule.set_attr("name", "new_rule");
                rule.selectors.push(XmlNode::new("selector"));
                rule.operations.push(XmlNode::new("operation"));
                editor.storm_mut().rules.push(rule);
                editor.selected = Some(editor.storm().rules.len() - 1);
                editor.dirty = true;
            }
            ui.label(self.t("ui_target_mod"));
            let mut target = self.storm_editor.as_ref().unwrap().target_mod;
            self.mod_selector(ui, "storm_target_mod", &mut target, false);
            self.storm_editor.as_mut().unwrap().target_mod = target;
            if primary_button(ui, &format!("✎ {}", self.t("ui_save_to_mod"))).clicked() {
                save = true;
            }
            if danger_button(ui, &self.t("ui_back")).clicked() {
                self.navigate_back();
            }
        });
        if save {
            self.save_storm_editor();
        }
        ui.add_space(8.0);

        // category + common sources
        let mut changed = false;
        let category_label = self.t("ui_category");
        let delete_label = self.t("ui_delete_rule");
        {
            let editor = self.storm_editor.as_mut().unwrap();
            ui.horizontal(|ui| {
                ui.label(format!("{category_label}:"));
                let mut cat = editor.storm().category.clone().unwrap_or_default();
                if ui
                    .add(egui::TextEdit::singleline(&mut cat).hint_text("Miscellaneous"))
                    .changed()
                {
                    editor.storm_mut().category = if cat.trim().is_empty() {
                        None
                    } else {
                        Some(cat)
                    };
                    changed = true;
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
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .min_scrolled_height(320.0)
                    .max_height(self.page_list_height(210.0))
                    .id_salt("storm_rules")
                    .show(ui, |ui| {
                        let editor = self.storm_editor.as_mut().unwrap();
                        for i in 0..editor.storm().rules.len() {
                            let rule = &editor.storm().rules[i];
                            let name = if rule.name().is_empty() {
                                "(unnamed)".to_owned()
                            } else {
                                rule.name().to_owned()
                            };
                            let label = format!(
                                "{name}\n{}s · {}o{}",
                                rule.selectors.len(),
                                rule.operations.len(),
                                if rule.comment().is_empty() {
                                    String::new()
                                } else {
                                    format!("  // {}", rule.comment())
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
                if self.storm_rule_detail(ui) {
                    changed = true;
                }
            });
        });
        if changed {
            self.storm_editor.as_mut().unwrap().dirty = true;
        }
        // XML preview
        card(ui, "XML", |ui| {
            let editor = self.storm_editor.as_ref().unwrap();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                // min_scrolled_height is the floor when the page layout
                // squeezes the area (default 64 = 4-5 lines); the page
                // itself scrolls, so reserving ~12 lines is fine
                .min_scrolled_height(180.0)
                .max_height(self.page_list_height(430.0))
                .id_salt("storm_xml")
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(editor.storm().serialize())
                            .monospace()
                            .size(12.0),
                    );
                });
        });
    }

    fn storm_rule_detail(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let Some(selected) = self.storm_editor.as_ref().and_then(|e| e.selected) else {
            ui.label(egui::RichText::new(self.t("ui_select_item")).color(MUTED));
            return false;
        };
        if selected >= self.storm_editor.as_ref().unwrap().storm().rules.len() {
            return false;
        }
        let mut delete = false;
        {
            let editor = self.storm_editor.as_mut().unwrap();
            let rule = &mut editor.storm_mut().rules[selected];
            for key in ["name", "comment", "mode"] {
                ui.horizontal(|ui| {
                    ui.label(format!("{key}:"));
                    let mut value = rule.attr(key).to_owned();
                    if ui.text_edit_singleline(&mut value).changed() {
                        rule.set_attr(key, &value);
                        changed = true;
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
                    ui.label(egui::RichText::new(format!("{name}:")).color(MUTED));
                    if ui.text_edit_singleline(value).changed() {
                        changed = true;
                    }
                    if ui.small_button("✕").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                rule.attrs.remove(i);
                changed = true;
            }
            if ui.small_button("＋ attribute").clicked() {
                rule.attrs.push(("new_attr".to_owned(), String::new()));
                changed = true;
            }
            ui.add_space(6.0);
            ui.label(egui::RichText::new("Conditions").strong().color(ACCENT));
            // Scope by rule index, same reason as the item editor:
            // collapsing-header state keys on the ui id, so unscoped
            // selector/operation trees would share open state across
            // rules.
            if ui
                .push_id(("storm-rule", selected, "selectors"), |ui| {
                    node_list_editor(ui, &mut rule.selectors, "selector")
                })
                .inner
            {
                changed = true;
            }
            ui.add_space(6.0);
            ui.label(egui::RichText::new("Operations").strong().color(ACCENT));
            if ui
                .push_id(("storm-rule", selected, "operations"), |ui| {
                    node_list_editor(ui, &mut rule.operations, "operation")
                })
                .inner
            {
                changed = true;
            }
        }
        ui.add_space(8.0);
        if danger_button(ui, &self.t("ui_delete_rule")).clicked() {
            delete = true;
        }
        if delete {
            let name = self.storm_editor.as_ref().unwrap().storm().rules[selected]
                .name()
                .to_owned();
            self.modal = Some(Modal::Confirm {
                title: self.t("ui_confirm_delete"),
                body: name,
                action: ConfirmAction::DeleteStormRule(selected),
            });
        }
        changed
    }

    fn save_storm_editor(&mut self) {
        let Some(editor) = &self.storm_editor else {
            return;
        };
        // validate + normalize rule names like the Java wizard
        let mut storm = editor.storm().clone();
        for rule in &mut storm.rules {
            let raw = rule.name().trim().to_owned();
            if raw.is_empty() || !valid_rule_name(&raw) {
                self.error(format!("Invalid rule name: '{raw}'"));
                return;
            }
            rule.set_attr("name", &raw.replace(' ', "_").to_lowercase());
            if rule.selectors.is_empty() || rule.operations.is_empty() {
                self.error(format!(
                    "Rule '{}' needs at least one selector and one operation",
                    rule.name()
                ));
                return;
            }
        }
        let Some(target) = editor.target_mod else {
            let msg = self.t("ui_select_mod_first");
            self.warn(msg);
            return;
        };
        let mut item = editor.item.clone();
        item.body = modforge_core::model::ItemBody::Storm(storm.clone());
        if let Some(m) = self.forge.as_mut().and_then(|f| f.mods.get_mut(target)) {
            if let Some(slot) = m.items.iter_mut().find(|i| **i == item) {
                *slot = item;
            } else {
                m.items.push(item);
            }
        }
        if let Some(e) = &mut self.storm_editor {
            *e.storm_mut() = storm;
            e.dirty = false;
        }
        self.mark_unexported(target);
        let msg = self.t("ui_item_changes_saved");
        self.success(msg);
    }
}

fn valid_rule_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ')
}

fn is_uuid(v: &str) -> bool {
    v.len() == 36
        && v.chars().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn uuid_like() -> String {
    // random hex shaped as a UUID (no uuid crate needed in the GUI)
    let hex = modforge_core::util::random_string(32);
    format!(
        "{}-{}-4{}-a{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[13..16],
        &hex[17..20],
        &hex[20..32]
    )
}

/// One attribute row; returns true when edited.
fn attribute_editor(ui: &mut egui::Ui, attr: &mut Attribute) -> bool {
    let mut changed = false;
    let info = field_info(attr.name);
    ui.horizontal_top(|ui| {
        let label = info.label_or(attr.name).to_owned();
        ui.allocate_ui_with_layout(
            egui::vec2(210.0, 20.0),
            egui::Layout::left_to_right(egui::Align::TOP),
            |ui| {
                ui.label(egui::RichText::new(label).strong()).on_hover_text(
                    if info.help.is_empty() {
                        attr.name.to_owned()
                    } else {
                        format!("{} — {}", attr.name, info.help)
                    },
                );
            },
        );
        match &mut attr.value {
            AttrValue::Bool(b) => {
                if ui.checkbox(b, "").changed() {
                    changed = true;
                }
            }
            AttrValue::Double(d) => {
                if info.scale != 1.0 {
                    let mut shown = *d / info.scale;
                    if ui
                        .add(egui::DragValue::new(&mut shown).speed(0.5))
                        .changed()
                    {
                        *d = shown * info.scale;
                        changed = true;
                    }
                } else if ui.add(egui::DragValue::new(d).speed(0.5)).changed() {
                    changed = true;
                }
                if !info.unit.is_empty() {
                    ui.label(egui::RichText::new(info.unit).color(MUTED));
                }
            }
            AttrValue::Enum(enum_name, constant, value) => {
                if let Some(values) = enum_values(enum_name) {
                    egui::ComboBox::from_id_salt(("enum", &attr.name))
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
                    .changed()
                {
                    *items = text
                        .split([',', ' ', '\n'])
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect();
                    changed = true;
                }
            }
            AttrValue::BuffParams(params) => {
                ui.vertical(|ui| {
                    let mut remove: Option<usize> = None;
                    for (i, param) in params.iter_mut().enumerate() {
                        if buff_param_editor(ui, param) {
                            changed = true;
                        }
                        if ui.small_button("✕").clicked() {
                            remove = Some(i);
                        }
                    }
                    if let Some(i) = remove {
                        params.remove(i);
                        changed = true;
                    }
                    if ui.button("＋ Add param").clicked() {
                        params.push(BuffParam::Op {
                            key: "strength".to_owned(),
                            op: modforge_core::model::BuffOp::Add,
                            value: 0.0,
                        });
                        changed = true;
                    }
                });
            }
            AttrValue::Str(s) | AttrValue::Uuid(s) => {
                // As wide as the editor allows: values range from
                // one word to full name lists / paths / sentences.
                let width = ui.available_width().max(120.0);
                if s.chars().count() > 90 {
                    if ui
                        .add(
                            egui::TextEdit::multiline(s)
                                .desired_rows(3)
                                .desired_width(width),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                } else if ui
                    .add(egui::TextEdit::singleline(s).desired_width(width))
                    .changed()
                {
                    changed = true;
                }
            }
            AttrValue::XmlNode(node) => {
                ui.vertical(|ui| {
                    if node.children.is_empty() && node.text.trim().is_empty() {
                        // Leaf reference element (ClothingPresetRef,
                        // PresetItem, …): edit its fields directly —
                        // Name is the target, the rest are parameters.
                        for (name, value) in &mut node.attrs {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("{name}:"))
                                        .color(MUTED)
                                        .size(12.0),
                                );
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(value)
                                            .desired_width(ui.available_width().max(120.0)),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            });
                        }
                    } else if xml_node_editor(ui, node) {
                        changed = true;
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
        if ui
            .add(egui::TextEdit::singleline(param.key_mut()).desired_width(150.0))
            .changed()
        {
            changed = true;
        }
        // searchable stat picker: filter by the typed key text
        egui::ComboBox::from_id_salt(("buffstat", param.key().to_owned()))
            .selected_text("▾")
            .width(36.0)
            .show_ui(ui, |ui| {
                let needle = param.key().to_lowercase();
                for info in BUFF_PARAMS
                    .iter()
                    .filter(|info| {
                        needle.is_empty()
                            || info.key.to_lowercase().contains(&needle)
                            || info.display_name.to_lowercase().contains(&needle)
                    })
                    .take(80)
                {
                    if ui
                        .selectable_label(
                            param.key() == info.key,
                            format!("{} ({})", info.display_name, info.key),
                        )
                        .on_hover_text(info.description)
                        .clicked()
                    {
                        *param.key_mut() = info.key.to_string();
                        changed = true;
                    }
                }
            });
        if let Some(name) = param.display_name() {
            ui.label(egui::RichText::new(name).color(MUTED).size(12.0));
        }
        let current_op = match param {
            BuffParam::Op { op, .. } => Some(*op),
            BuffParam::Flag(_) => None,
        };
        egui::ComboBox::from_id_salt(("buffop", param.key().to_owned()))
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
                                *param = BuffParam::Op {
                                    key: text.clone(),
                                    op,
                                    value: 0.0,
                                };
                            }
                        }
                        changed = true;
                    }
                }
                if ui.selectable_label(current_op.is_none(), "flag").clicked() {
                    if let BuffParam::Op { key, .. } = param {
                        *param = BuffParam::Flag(key.clone());
                        changed = true;
                    }
                }
            });
        if let BuffParam::Op { value, .. } = param {
            if ui.add(egui::DragValue::new(value).speed(0.5)).changed() {
                changed = true;
            }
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
            if xml_node_editor_inner(ui, node, path) {
                changed = true;
            }
        } else {
            let default_open = node.descendant_count() <= 8;
            egui::CollapsingHeader::new(node.summary())
                .id_salt(("xmlnode", path))
                .default_open(default_open)
                .show(ui, |ui| {
                    if xml_node_editor_inner(ui, node, path) {
                        changed = true;
                    }
                });
        }
    });
    changed
}

fn xml_node_editor_inner(ui: &mut egui::Ui, node: &mut XmlNode, path: &str) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("<").color(MUTED));
        if ui
            .add(egui::TextEdit::singleline(&mut node.tag).desired_width(150.0))
            .changed()
        {
            changed = true;
        }
        let mut remove_attr: Option<usize> = None;
        for (i, (name, value)) in node.attrs.iter_mut().enumerate() {
            if ui
                .add(egui::TextEdit::singleline(name).desired_width(110.0))
                .changed()
            {
                changed = true;
            }
            ui.label("=");
            if ui
                .add(egui::TextEdit::singleline(value).desired_width(150.0))
                .changed()
            {
                changed = true;
            }
            if ui.small_button("✕").clicked() {
                remove_attr = Some(i);
            }
        }
        if let Some(i) = remove_attr {
            node.attrs.remove(i);
            changed = true;
        }
        if ui.small_button("＋ attr").clicked() {
            node.attrs.push(("new_attr".to_owned(), String::new()));
            changed = true;
        }
        ui.label(egui::RichText::new(">").color(MUTED));
    });
    if node.children.is_empty() {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("text:").color(MUTED).size(12.0));
            if ui
                .add(egui::TextEdit::singleline(&mut node.text).desired_width(300.0))
                .changed()
            {
                changed = true;
            }
        });
    }
    ui.indent(("xmlnode-children", path), |ui| {
        let mut remove_child: Option<usize> = None;
        for (i, child) in node.children.iter_mut().enumerate() {
            ui.horizontal_top(|ui| {
                if xml_node_editor_at(ui, child, &format!("{path}/{i}")) {
                    changed = true;
                }
                if ui.small_button("✕").clicked() {
                    remove_child = Some(i);
                }
            });
        }
        if let Some(i) = remove_child {
            node.children.remove(i);
            changed = true;
        }
        if ui.small_button("＋ child").clicked() {
            node.children.push(XmlNode::new("node"));
            changed = true;
        }
    });
    changed
}

fn node_list_editor(ui: &mut egui::Ui, nodes: &mut Vec<XmlNode>, default_tag: &str) -> bool {
    let mut changed = false;
    let mut remove: Option<usize> = None;
    for (i, node) in nodes.iter_mut().enumerate() {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                if xml_node_editor_at(ui, node, &format!("{default_tag}/{i}")) {
                    changed = true;
                }
            });
            if ui.small_button("✕").clicked() {
                remove = Some(i);
            }
        });
        ui.separator();
    }
    if let Some(i) = remove {
        nodes.remove(i);
        changed = true;
    }
    if ui.button(format!("＋ {default_tag}")).clicked() {
        nodes.push(XmlNode::new(default_tag));
        changed = true;
    }
    changed
}

// keep DANGER referenced for delete buttons in this module's palette
const fn _palette() -> egui::Color32 {
    DANGER
}
