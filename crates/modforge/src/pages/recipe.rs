//! Blacksmith recipe-builder wizard page: guided form over
//! core `blacksmith_recipe` — template picker (loaded
//! vanilla or mod recipes, cloned shape-for-shape), fields,
//! ingredient/product rows with per-section pickers over
//! the loaded item pools (vanilla + already-loaded mods,
//! source labelled per entry; nothing autoloads — an
//! unloaded source loads only from the explicit load row,
//! through the load queue; manual id entry always works),
//! live validation + dry-run plan preview, and a Build
//! button applying the bundle into the target mod in
//! memory (export writes it, like every other edit).

use super::{
    combo_value, muted_label, muted_small, page_header, search_field, section_label, App, DANGER,
    SUCCESS, WARNING,
};
use modforge_core::blacksmith_recipe::{
    apply_plan, bundle_text, plan_from_bundle_text, plan_recipe, spec_from_template,
    template_choices, template_from_pool, Ingredient, IssueSeverity, LocalizationScope, Product,
    RecipeCategory, RecipeIssue, RecipePlan, RecipeSpec, RecipeTemplate, TemplateChoice, Workpiece,
};
use std::num::NonZeroU32;

/// One picker result: (item id, label, class, source
/// label). The source is shown per entry: the same item
/// id can exist in vanilla and in a loaded mod, and which
/// pool a row came from is the user's to see.
type PickerRow = (String, String, String, String);

/// Where a template/picker entry comes from: the loaded
/// base game, or one already-loaded mod (by id — indices
/// move under a rescan, ids do not).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecipeSource {
    Vanilla,
    Mod(String),
}

impl RecipeSource {
    /// Display label: the localised vanilla name, or
    /// `Title (modid)` for a mod (bare id when the mod is
    /// no longer in the list).
    fn label(&self, vanilla_label: &str, mods: &[modforge_core::model::ModData]) -> String {
        match self {
            RecipeSource::Vanilla => vanilla_label.to_owned(),
            RecipeSource::Mod(id) => mods
                .iter()
                .find(|m| &m.id == id)
                .map_or_else(|| id.clone(), |m| format!("{} ({})", m.title(), m.id)),
        }
    }
}

/// Wizard form state. Ids stay strings while typing (the
/// plan validates); generated document/perk GUIDs are
/// pinned back into the form after the first plan so the
/// preview and the build name the same rows.
#[derive(Default)]
pub struct RecipeState {
    pub target_mod: Option<usize>,
    /// Picked template: (source, recipe id). The source
    /// matters — two loaded pools can hold the same
    /// recipe id with different row shapes.
    pub template: Option<(RecipeSource, String)>,
    /// Source picked in the explicit load row.
    pub load_source: Option<RecipeSource>,
    pub name: String,
    pub description: String,
    pub recipe_id: String,
    pub document_id: String,
    pub perk_id: String,
    pub icon: String,
    pub category: RecipeCategory,
    pub workpiece: Workpiece,
    pub workpiece_custom: String,
    pub min_skill: u32,
    pub localization_all: bool,
    pub ingredients: Vec<(String, u32)>,
    pub products: Vec<(String, u32)>,
    /// Per-section picker searches: ingredients and
    /// products search independently, each with its own
    /// ✕ clear button (`search_field`).
    pub ingredient_search: String,
    pub product_search: String,
    /// Cached template choices per loaded source, keyed
    /// by items generation.
    template_cache: Option<(u64, Vec<(RecipeSource, TemplateChoice)>)>,
    /// Cached picker results per section, keyed by
    /// (generation, search).
    ingredient_picker_cache: Option<(u64, String, Vec<PickerRow>)>,
    product_picker_cache: Option<(u64, String, Vec<PickerRow>)>,
    /// Cached dry-run plan, keyed by form fingerprint.
    plan_cache: Option<(String, RecipePlan)>,
    /// Cached Text-override plan, keyed by (form
    /// fingerprint, override text): applying the text
    /// parses XML and scans the known pool, which must
    /// not happen per frame.
    text_plan_cache: Option<(String, String, RecipePlan)>,
    /// Text view open (editable bundle XML) vs the form's
    /// plan preview.
    pub view_text: bool,
    /// Text-view buffer. Kept intact while invalid:
    /// invalid text blocks switching back and building,
    /// never gets silently reverted.
    pub xml_text: String,
    /// Last text seeded from the plan; an unedited buffer
    /// reseeds when the form plan changes.
    xml_seed: String,
    /// Valid edited bundle text: wins over the form for
    /// the generated rows until discarded.
    pub xml_override: Option<String>,
    /// Why the current buffer is not a coherent bundle
    /// (line/column for parse errors).
    pub xml_error: Option<String>,
    pub status: Option<String>,
}

impl RecipeState {
    fn spec(&self) -> RecipeSpec {
        RecipeSpec {
            recipe_id: self.recipe_id.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            category: self.category,
            workpiece: match &self.workpiece {
                Workpiece::Custom(_) => Workpiece::parse(&self.workpiece_custom),
                other => other.clone(),
            },
            min_skill: self.min_skill,
            icon: self.icon.clone(),
            ingredients: self
                .ingredients
                .iter()
                .map(|(item, amount)| Ingredient {
                    item: item.clone(),
                    amount: NonZeroU32::new(*amount).unwrap_or(NonZeroU32::MIN),
                })
                .collect(),
            products: self
                .products
                .iter()
                .map(|(item, threshold)| Product {
                    item: item.clone(),
                    threshold: u8::try_from((*threshold).min(100)).unwrap_or(100),
                })
                .collect(),
            document_id: self.document_id.clone(),
            perk_id: self.perk_id.clone(),
            template_recipe_id: self.template.as_ref().map(|(_, id)| id.clone()),
            localization_scope: if self.localization_all {
                LocalizationScope::All
            } else {
                LocalizationScope::English
            },
            ..RecipeSpec::default()
        }
    }

    fn apply_template_spec(&mut self, spec: RecipeSpec) {
        self.category = spec.category;
        self.workpiece = spec.workpiece.clone();
        if let Workpiece::Custom(name) = spec.workpiece {
            self.workpiece_custom = name;
        }
        self.min_skill = spec.min_skill;
        self.icon = spec.icon;
        self.ingredients = spec
            .ingredients
            .into_iter()
            .map(|i| (i.item, i.amount.get()))
            .collect();
        self.products = spec
            .products
            .into_iter()
            .map(|p| (p.item, u32::from(p.threshold)))
            .collect();
    }
}

impl App {
    pub(super) fn recipe_page(&mut self, ui: &mut egui::Ui) {
        page_header(ui, &self.t("ui_recipe_builder"), &self.t("ui_recipe_note"));
        // Labels borrowed before the form's mutable borrows.
        let label_target_mod = self.t("ui_recipe_target_mod");
        let label_template = self.t("ui_recipe_template");
        let label_no_mod = self.t("ui_recipe_no_mod");
        let label_template_none = self.t("ui_recipe_template_none");
        let label_localization_all = self.t("ui_recipe_localization_all");
        let label_amount = self.t("ui_recipe_amount");
        let label_threshold = self.t("ui_recipe_threshold");
        let label_name = self.t("ui_recipe_name");
        let label_description = self.t("ui_recipe_description");
        let label_recipe_id = self.t("ui_recipe_id");
        let label_min_skill = self.t("ui_recipe_min_skill");
        let label_icon = self.t("ui_recipe_icon");
        let label_picker_search = self.t("ui_recipe_picker_search");
        let label_picker = self.t("ui_recipe_picker");
        let label_picker_note = self.t("ui_recipe_picker_note");
        let label_vanilla = self.t("ui_recipe_vanilla");
        let label_sources_note = self.t("ui_recipe_sources_note");
        let label_load_source = self.t("ui_recipe_load_source");
        let label_load_now = self.t("ui_load_now");
        if self.recipe.target_mod.is_none() {
            self.recipe.target_mod = self.edit_mod;
        }
        let mod_titles: Vec<String> = self
            .forge()
            .mods
            .iter()
            .map(|m| format!("{} ({})", m.title(), m.id))
            .collect();
        let game_loaded = self.forge().game_data_loaded && !self.forge().game.items.is_empty();
        // Template choices from already-loaded pools only
        // (vanilla + full-loaded mods) — opening this page
        // loads nothing; metadata mods contribute nothing
        // until the explicit load row below loads them.
        let generation = self.items_generation;
        if self
            .recipe
            .template_cache
            .as_ref()
            .is_none_or(|(cached, _)| *cached != generation)
        {
            let mut choices: Vec<(RecipeSource, TemplateChoice)> = Vec::new();
            if game_loaded {
                choices.extend(
                    template_choices(&self.forge().game.items)
                        .into_iter()
                        .map(|choice| (RecipeSource::Vanilla, choice)),
                );
            }
            for m in self.forge().mods.iter().filter(|m| !m.is_metadata()) {
                choices.extend(
                    template_choices(&m.items)
                        .into_iter()
                        .map(|choice| (RecipeSource::Mod(m.id.clone()), choice)),
                );
            }
            self.recipe.template_cache = Some((generation, choices));
        }
        // Sources that could still be loaded explicitly:
        // vanilla when the base game is not loaded, plus
        // every metadata-only mod.
        let mut unloaded_sources: Vec<(RecipeSource, String)> = Vec::new();
        if !game_loaded {
            unloaded_sources.push((RecipeSource::Vanilla, label_vanilla.clone()));
        }
        for m in self.forge().mods.iter().filter(|m| m.is_metadata()) {
            unloaded_sources.push((
                RecipeSource::Mod(m.id.clone()),
                format!("{} ({})", m.title(), m.id),
            ));
        }
        if self
            .recipe
            .load_source
            .as_ref()
            .is_none_or(|picked| !unloaded_sources.iter().any(|(source, _)| source == picked))
        {
            self.recipe.load_source = unloaded_sources.first().map(|(source, _)| source.clone());
        }
        let template_unavailable =
            self.recipe.template.is_some() && self.recipe_template().is_none();
        let templates = self
            .recipe
            .template_cache
            .as_ref()
            .map(|(_, choices)| choices.clone())
            .unwrap_or_default();

        // ── Target + template ──
        ui.horizontal(|ui| {
            let selected = self
                .recipe
                .target_mod
                .and_then(|i| mod_titles.get(i).cloned())
                .unwrap_or_else(|| label_no_mod.clone());
            combo_value(
                ui,
                "recipe_target_mod",
                &label_target_mod,
                selected,
                &mut self.recipe.target_mod,
                std::iter::once((None, label_no_mod.clone())).chain(
                    mod_titles
                        .iter()
                        .enumerate()
                        .map(|(i, title)| (Some(i), title.clone())),
                ),
            );
            let template_selected = self.recipe.template.as_ref().map_or_else(
                || label_template_none.clone(),
                |(source, id)| {
                    format!(
                        "{id} — {}",
                        source.label(&label_vanilla, &self.forge().mods)
                    )
                },
            );
            let template_options: Vec<(Option<(RecipeSource, String)>, String)> =
                std::iter::once((None, label_template_none.clone()))
                    .chain(templates.iter().map(|(source, choice)| {
                        (
                            Some((source.clone(), choice.recipe_id.clone())),
                            format!(
                                "{} — {}",
                                choice.recipe_id,
                                source.label(&label_vanilla, &self.forge().mods)
                            ),
                        )
                    }))
                    .collect();
            combo_value(
                ui,
                "recipe_template",
                &label_template,
                template_selected,
                &mut self.recipe.template,
                template_options,
            );
            let clone_enabled = self.recipe.template.is_some() && !template_unavailable;
            if ui
                .add_enabled(
                    clone_enabled,
                    egui::Button::new(self.t("ui_recipe_clone_template")),
                )
                .clicked()
                && let Some(template) = self.recipe_template()
            {
                let spec = spec_from_template(&template);
                self.recipe.apply_template_spec(spec);
            }
        });
        muted_small(ui, label_sources_note);
        if !game_loaded {
            muted_small(ui, self.t("ui_recipe_game_not_loaded"));
        }
        if template_unavailable {
            ui.colored_label(WARNING, self.t("ui_recipe_template_unavailable"));
        }
        // Explicit load row: the only way this page loads
        // a source, through the shared load queue (label
        // shows Queued…/Loading… like everywhere else).
        if !unloaded_sources.is_empty() {
            ui.horizontal(|ui| {
                let selected = self
                    .recipe
                    .load_source
                    .as_ref()
                    .and_then(|picked| {
                        unloaded_sources
                            .iter()
                            .find(|(source, _)| source == picked)
                            .map(|(_, label)| label.clone())
                    })
                    .unwrap_or_default();
                combo_value(
                    ui,
                    "recipe_load_source",
                    &label_load_source,
                    selected,
                    &mut self.recipe.load_source,
                    unloaded_sources
                        .iter()
                        .map(|(source, label)| (Some(source.clone()), label.clone())),
                );
                if let Some(source) = self.recipe.load_source.clone() {
                    let load = match &source {
                        RecipeSource::Vanilla => crate::app::QueuedLoad::GameData,
                        RecipeSource::Mod(id) => crate::app::QueuedLoad::ModContent {
                            id: id.clone(),
                            then: None,
                        },
                    };
                    let button_label = self.queued_load_label(&load, &label_load_now).into_owned();
                    if ui.button(button_label).clicked() {
                        self.enqueue_load(load);
                    }
                }
            });
        }

        // ── Fields ──
        egui::Grid::new("recipe_fields")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label(&label_name);
                ui.add(
                    egui::TextEdit::singleline(&mut self.recipe.name)
                        .hint_text(&label_name)
                        .desired_width(420.0),
                );
                ui.end_row();
                ui.label(&label_description);
                ui.add(
                    egui::TextEdit::multiline(&mut self.recipe.description)
                        .hint_text(&label_description)
                        .desired_width(420.0)
                        .desired_rows(2),
                );
                ui.end_row();
                ui.label(&label_recipe_id);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.recipe.recipe_id)
                            .hint_text(&label_recipe_id)
                            .desired_width(220.0),
                    );
                    muted_small(ui, self.t("ui_recipe_id_hint"));
                });
                ui.end_row();
                ui.label("");
                ui.horizontal(|ui| {
                    combo_value(
                        ui,
                        "recipe_category",
                        &self.t("ui_recipe_category"),
                        self.recipe.category.as_str(),
                        &mut self.recipe.category,
                        RecipeCategory::ALL
                            .into_iter()
                            .map(|c| (c, c.as_str().to_owned())),
                    );
                    let workpiece_label = match &self.recipe.workpiece {
                        Workpiece::Custom(_) => "custom".to_owned(),
                        other => other.as_str().to_owned(),
                    };
                    combo_value(
                        ui,
                        "recipe_workpiece",
                        &self.t("ui_recipe_workpiece"),
                        workpiece_label,
                        &mut self.recipe.workpiece,
                        [
                            Workpiece::Sword,
                            Workpiece::Longsword,
                            Workpiece::Axe,
                            Workpiece::Horseshoe,
                            Workpiece::Custom(String::new()),
                        ]
                        .into_iter()
                        .map(|w| {
                            let label = match &w {
                                Workpiece::Custom(_) => "custom".to_owned(),
                                other => other.as_str().to_owned(),
                            };
                            (w, label)
                        }),
                    );
                    if matches!(self.recipe.workpiece, Workpiece::Custom(_)) {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.recipe.workpiece_custom)
                                .hint_text("workpiece")
                                .desired_width(140.0),
                        );
                    }
                });
                ui.end_row();
                ui.label(&label_min_skill);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut self.recipe.min_skill)
                            .range(0..=30)
                            .prefix(format!("{label_min_skill}: ")),
                    );
                    ui.label(&label_icon);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.recipe.icon)
                            .hint_text(&label_icon)
                            .desired_width(180.0),
                    );
                    ui.checkbox(
                        &mut self.recipe.localization_all,
                        label_localization_all.clone(),
                    );
                });
                ui.end_row();
            });

        // ── Ingredients / products ──
        // Each section collapses on its own (distinct
        // id_salt, open by default): folding ingredients
        // away never hides the products, or vice versa.
        // Each also carries its own picker search (✕ clear
        // at the end of the field, via `search_field`), so
        // an ingredient search never disturbs the product
        // one. Picker rows are computed before the section
        // closures borrow the form mutably.
        let ingredient_picker_rows = self.recipe_picker_rows(PickerKind::Ingredient);
        let product_picker_rows = self.recipe_picker_rows(PickerKind::Product);
        let ingredients_title = format!(
            "{} ({})",
            self.t("ui_recipe_ingredients"),
            self.recipe.ingredients.len()
        );
        egui::CollapsingHeader::new(ingredients_title)
            .id_salt("recipe_ingredients_section")
            .default_open(true)
            .show(ui, |ui| {
                recipe_item_rows(ui, &mut self.recipe.ingredients, &label_amount, 1..=999);
                if ui.button(self.t("ui_recipe_add_ingredient")).clicked() {
                    self.recipe.ingredients.push((String::new(), 1));
                }
                let mut add: Option<String> = None;
                recipe_picker_ui(
                    ui,
                    &label_picker,
                    &label_picker_search,
                    &label_picker_note,
                    &mut self.recipe.ingredient_search,
                    &ingredient_picker_rows,
                    &mut add,
                );
                if let Some(id) = add {
                    self.recipe.ingredients.push((id, 1));
                }
            });
        let products_title = format!(
            "{} ({})",
            self.t("ui_recipe_products"),
            self.recipe.products.len()
        );
        egui::CollapsingHeader::new(products_title)
            .id_salt("recipe_products_section")
            .default_open(true)
            .show(ui, |ui| {
                recipe_item_rows(ui, &mut self.recipe.products, &label_threshold, 0..=100);
                if ui.button(self.t("ui_recipe_add_product")).clicked() {
                    self.recipe.products.push((String::new(), 0));
                }
                let mut add: Option<String> = None;
                recipe_picker_ui(
                    ui,
                    &label_picker,
                    &label_picker_search,
                    &label_picker_note,
                    &mut self.recipe.product_search,
                    &product_picker_rows,
                    &mut add,
                );
                if let Some(id) = add {
                    self.recipe.products.push((id, 0));
                }
            });

        // ── Live validation + plan preview / XML text ──
        section_label(ui, self.t("ui_recipe_plan"));
        let Some(target_index) = self.recipe.target_mod else {
            muted_label(ui, self.t("ui_recipe_no_mod"));
            return;
        };
        if target_index >= self.forge().mods.len() {
            muted_label(ui, self.t("ui_recipe_no_mod"));
            return;
        }
        let plan = self.recipe_plan(target_index);
        for issue in &plan.issues {
            let color = match issue.severity {
                IssueSeverity::Error => DANGER,
                IssueSeverity::Warning => WARNING,
            };
            ui.colored_label(color, &issue.message);
        }
        // Form/Text toggle: Form is the plan preview, Text
        // is the generated bundle as editable XML.
        // Invalid text blocks switching back (buffer kept
        // intact) and blocks Build below.
        ui.horizontal(|ui| {
            if ui
                .selectable_label(!self.recipe.view_text, self.t("ui_edit_form"))
                .clicked()
                && self.recipe.xml_error.is_none()
            {
                self.recipe.view_text = false;
            }
            if ui
                .selectable_label(self.recipe.view_text, self.t("ui_edit_text"))
                .clicked()
                && !self.recipe.view_text
            {
                // Seed from the current plan when the buffer
                // is empty or still holds the last seed
                // unedited; edited text is never reseeded
                // away.
                if self.recipe.xml_text.is_empty() || self.recipe.xml_text == self.recipe.xml_seed {
                    self.recipe.xml_text = bundle_text(&plan);
                    self.recipe.xml_seed.clone_from(&self.recipe.xml_text);
                    self.recipe.xml_error = None;
                }
                self.recipe.view_text = true;
            }
            if self.recipe.xml_override.is_some() {
                muted_small(ui, self.t("ui_recipe_xml_edited"));
                if ui.small_button(self.t("ui_recipe_xml_reset")).clicked() {
                    self.recipe.xml_override = None;
                    self.recipe.xml_error = None;
                    self.recipe.xml_text.clear();
                    self.recipe.xml_seed.clear();
                    self.recipe.view_text = false;
                }
            }
        });
        if self.recipe.view_text {
            muted_small(ui, self.t("ui_recipe_xml_note"));
            let response = ui.add(
                egui::TextEdit::multiline(&mut self.recipe.xml_text)
                    .code_editor()
                    .desired_rows(18)
                    .desired_width(f32::INFINITY),
            );
            if response.changed() {
                self.recipe_validate_xml(target_index);
            }
            if let Some(error) = &self.recipe.xml_error {
                ui.colored_label(DANGER, error.clone());
            }
        } else {
            egui::ScrollArea::vertical()
                .id_salt("recipe_plan_preview")
                .max_height(220.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.monospace(plan.to_text());
                });
        }
        if let Some(status) = &self.recipe.status {
            ui.colored_label(SUCCESS, status.clone());
        }
        let build_enabled = !plan.has_errors() && self.recipe.xml_error.is_none();
        if ui
            .add_enabled(build_enabled, egui::Button::new(self.t("ui_recipe_build")))
            .clicked()
        {
            self.recipe_build(target_index);
        }
    }

    /// Template bundle for the picked template, from its
    /// own loaded pool (never loads anything). `None`
    /// when that source is not loaded (any more) or holds
    /// no such recipe.
    fn recipe_template(&self) -> Option<RecipeTemplate> {
        let (source, template_id) = self.recipe.template.as_ref()?;
        match source {
            RecipeSource::Vanilla => {
                if !self.forge().game_data_loaded {
                    return None;
                }
                template_from_pool(&self.forge().game.items, template_id)
            }
            RecipeSource::Mod(id) => {
                let m = self
                    .forge()
                    .mods
                    .iter()
                    .find(|m| &m.id == id && !m.is_metadata())?;
                template_from_pool(&m.items, template_id)
            }
        }
    }

    /// Picker rows for the current search, cached: scanning
    /// the base-game pool per frame would tax every frame
    /// for a list that only changes with the search text.
    fn recipe_picker_rows(&mut self, kind: PickerKind) -> Vec<PickerRow> {
        let search = match kind {
            PickerKind::Ingredient => &self.recipe.ingredient_search,
            PickerKind::Product => &self.recipe.product_search,
        }
        .trim()
        .to_lowercase();
        if search.is_empty() {
            return Vec::new();
        }
        let generation = self.items_generation;
        let cache = match kind {
            PickerKind::Ingredient => &self.recipe.ingredient_picker_cache,
            PickerKind::Product => &self.recipe.product_picker_cache,
        };
        if let Some((cached_generation, cached_search, rows)) = cache
            && *cached_generation == generation
            && *cached_search == search
        {
            return rows.clone();
        }
        // Every already-loaded pool: vanilla first, then
        // full-loaded mods in list order. Matches are
        // capped while collecting (a one-letter search
        // over the base game must not build a huge vec);
        // sorted afterwards, first 50 shown.
        let label_vanilla = self.t("ui_recipe_vanilla");
        let mut pools: Vec<(String, &[modforge_core::model::ModItem])> = Vec::new();
        if self.forge().game_data_loaded {
            pools.push((label_vanilla, &self.forge().game.items));
        }
        for m in self.forge().mods.iter().filter(|m| !m.is_metadata()) {
            pools.push((format!("{} ({})", m.title(), m.id), &m.items));
        }
        let mut rows: Vec<PickerRow> = Vec::new();
        for (source_label, items) in pools {
            for item in items {
                if rows.len() >= 200 {
                    break;
                }
                if item.id.to_lowercase().contains(&search)
                    || item.display_label_ref().to_lowercase().contains(&search)
                {
                    rows.push((
                        item.id.clone(),
                        item.display_label(),
                        item.entry.class.to_owned(),
                        source_label.clone(),
                    ));
                }
            }
        }
        rows.sort_by(|a, b| {
            a.1.cmp(&b.1)
                .then_with(|| a.0.cmp(&b.0))
                .then_with(|| a.3.cmp(&b.3))
        });
        rows.truncate(50);
        match kind {
            PickerKind::Ingredient => {
                self.recipe.ingredient_picker_cache = Some((generation, search, rows.clone()));
            }
            PickerKind::Product => {
                self.recipe.product_picker_cache = Some((generation, search, rows.clone()));
            }
        }
        rows
    }

    /// Reference/collision pool: every already-loaded
    /// pool (vanilla + full-loaded mods; the target is
    /// among them when loaded, and contributes nothing
    /// while metadata-only).
    fn recipe_known_pool(&self) -> Vec<&modforge_core::model::ModItem> {
        let mut known: Vec<&modforge_core::model::ModItem> = Vec::new();
        if self.forge().game_data_loaded {
            known.extend(self.forge().game.items.iter());
        }
        for m in self.forge().mods.iter().filter(|m| !m.is_metadata()) {
            known.extend(m.items.iter());
        }
        known
    }

    /// The plan the page shows and Build applies: the
    /// form plan, with valid Text-view edits winning for
    /// the generated rows. An override that no longer
    /// validates (target loaded meanwhile and now
    /// collides, …) surfaces as a plan error, never a
    /// silent fallback to the form bundle.
    fn recipe_plan(&mut self, target_index: usize) -> RecipePlan {
        let base = self.recipe_base_plan(target_index);
        let Some(text) = self.recipe.xml_override.clone() else {
            return base;
        };
        let fingerprint = self
            .recipe
            .plan_cache
            .as_ref()
            .map(|(fingerprint, _)| fingerprint.clone())
            .unwrap_or_default();
        if let Some((cached_fingerprint, cached_text, plan)) = &self.recipe.text_plan_cache
            && *cached_fingerprint == fingerprint
            && *cached_text == text
        {
            return plan.clone();
        }
        let known = self.recipe_known_pool();
        let plan = match plan_from_bundle_text(
            &base,
            &text,
            &self.forge().mods[target_index],
            if known.is_empty() {
                None
            } else {
                Some(known.as_slice())
            },
        ) {
            Ok(plan) => plan,
            Err(error) => {
                let mut plan = base;
                plan.issues.push(RecipeIssue {
                    severity: IssueSeverity::Error,
                    message: error,
                });
                plan
            }
        };
        self.recipe.text_plan_cache = Some((fingerprint, text, plan.clone()));
        plan
    }

    /// Validate the Text-view buffer against the form
    /// plan: coherent text becomes the override (the
    /// generated bundle reflects it), incoherent text
    /// records the error and blocks switching/building
    /// with the buffer kept intact.
    fn recipe_validate_xml(&mut self, target_index: usize) {
        let base = self.recipe_base_plan(target_index);
        let known = self.recipe_known_pool();
        let text = self.recipe.xml_text.clone();
        match plan_from_bundle_text(
            &base,
            &text,
            &self.forge().mods[target_index],
            if known.is_empty() {
                None
            } else {
                Some(known.as_slice())
            },
        ) {
            Ok(_) => {
                self.recipe.xml_override = Some(text);
                self.recipe.xml_error = None;
            }
            Err(error) => {
                self.recipe.xml_error = Some(error);
            }
        }
    }

    /// Dry-run plan for the current form, cached by form
    /// fingerprint (planning scans the known pool per
    /// reference; the form only changes on edits). Pins
    /// generated GUIDs into the form so preview == build.
    fn recipe_base_plan(&mut self, target_index: usize) -> RecipePlan {
        let spec = self.recipe.spec();
        let target = &self.forge().mods[target_index];
        // Template source is part of the fingerprint: the
        // same recipe id from vanilla vs a mod clones
        // different row shapes, and the spec JSON only
        // carries the id.
        let fingerprint = format!(
            "{}|{}|{}|{}|{}|{:?}",
            spec.to_json(),
            target.id,
            target.items.len(),
            self.items_generation,
            self.forge().game_data_loaded,
            self.recipe.template
        );
        if let Some((cached, plan)) = &self.recipe.plan_cache
            && *cached == fingerprint
        {
            return plan.clone();
        }
        let template = self.recipe_template();
        // An ingredient/product from a loaded mod
        // validates; an id another loaded pool already
        // owns collides by name.
        let known = self.recipe_known_pool();
        let plan = plan_recipe(
            &spec,
            target,
            if known.is_empty() {
                None
            } else {
                Some(known.as_slice())
            },
            template.as_ref(),
        );
        if self.recipe.document_id.trim().is_empty() {
            self.recipe.document_id.clone_from(&plan.document_id);
        }
        if self.recipe.perk_id.trim().is_empty() {
            self.recipe.perk_id.clone_from(&plan.perk_id);
        }
        self.recipe.plan_cache = Some((fingerprint, plan.clone()));
        plan
    }

    /// Build into the target mod in memory: deliberate
    /// click, so a metadata target full-loads first (the
    /// add-to-mod rule), then a fresh plan against the
    /// loaded mod applies with snapshot rollback inside
    /// core. Export writes the bundle like any other edit.
    fn recipe_build(&mut self, target_index: usize) {
        if let Some(error) = self.recipe.xml_error.clone() {
            self.warn(error);
            return;
        }
        if !self.ensure_mod_loaded_sync(target_index) {
            return;
        }
        self.recipe.plan_cache = None;
        let plan = self.recipe_plan(target_index);
        if plan.has_errors() {
            if let Some(error) = plan.errors().next() {
                self.warn(error.message.clone());
            }
            return;
        }
        let target_name = self.forge().mods[target_index].title().to_owned();
        let result = self
            .forge
            .as_mut()
            .and_then(|forge| forge.mods.get_mut(target_index))
            .map(|target| apply_plan(target, &plan));
        match result {
            Some(Ok(applied)) => {
                self.mark_unexported(target_index);
                self.items_generation = self.items_generation.wrapping_add(1);
                self.recipe.status =
                    Some(self.tf("ui_recipe_built", &[&applied.recipe_id, &target_name]));
                self.success_key("ui_recipe_built", &[&applied.recipe_id, &target_name]);
            }
            Some(Err(e)) => self.warn(e.to_string()),
            None => self.warn_key("ui_recipe_no_mod", &[]),
        }
    }
}

/// Which section a picker search belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerKind {
    Ingredient,
    Product,
}

/// One section's picker: search field with ✕ clear at its
/// end (`search_field`, the shared widget), then the
/// cached results with a + add button per row. Uniform
/// row height; results only change with the search text.
fn recipe_picker_ui(
    ui: &mut egui::Ui,
    label_picker: &str,
    label_search: &str,
    label_note: &str,
    search: &mut String,
    rows: &[PickerRow],
    add: &mut Option<String>,
) {
    ui.horizontal(|ui| {
        ui.label(label_picker);
        search_field(ui, search, label_search, 280.0, None);
        muted_small(ui, label_note.to_owned());
    });
    for (id, label, class, source) in rows {
        ui.horizontal(|ui| {
            if ui.small_button("+").clicked() {
                *add = Some(id.clone());
            }
            ui.label(format!("{label}  ({class})"));
            muted_small(ui, id.clone());
            muted_small(ui, format!("— {source}"));
        });
    }
}

/// Ingredient/product rows: item id text (manual entry
/// always), amount/threshold drag, remove. Uniform row
/// height; the list only grows on the Add button/picker.
fn recipe_item_rows(
    ui: &mut egui::Ui,
    rows: &mut Vec<(String, u32)>,
    amount_label: &str,
    range: std::ops::RangeInclusive<u32>,
) {
    let mut remove: Option<usize> = None;
    for (index, (item, amount)) in rows.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(item)
                    .hint_text("item id")
                    .desired_width(380.0),
            );
            ui.label(amount_label);
            ui.add(
                egui::DragValue::new(amount)
                    .range(range.clone())
                    .prefix(format!("{amount_label}: ")),
            );
            if ui.small_button("✕").clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        rows.remove(index);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_labels_name_vanilla_and_mod() {
        let mods = vec![modforge_core::model::ModData::new(
            "cool_mod",
            "Cool Mod",
            "",
            "me",
            "1.0",
            "2026-01-01",
        )];
        assert_eq!(RecipeSource::Vanilla.label("Vanilla", &mods), "Vanilla");
        assert_eq!(
            RecipeSource::Mod("cool_mod".into()).label("Vanilla", &mods),
            "Cool Mod (cool_mod)"
        );
        // A mod that left the list still labels by id.
        assert_eq!(
            RecipeSource::Mod("gone".into()).label("Vanilla", &mods),
            "gone"
        );
    }
}
