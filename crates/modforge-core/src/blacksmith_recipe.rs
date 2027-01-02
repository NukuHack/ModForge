//! Blacksmith recipe builder: one guided spec generates the
//! whole bundle a forgeable recipe needs — a `Document`
//! sketch row, a `BlacksmithRecipes` row, a hidden teaching
//! `perk`, its `perk_script` row (plus `perk_recipe` when a
//! vanilla template carries one) and the
//! `ui_nm_recipe_*` / `ui_in_recipe_*` localisation rows —
//! instead of five hand-kept tables drifting apart.
//!
//! Shapes are derived, never copied from another tool's
//! catalogue: table/row/identity names come from the
//! registry (`data_tables::ENTRIES`: `BlacksmithRecipe`
//! `Id` in `BlacksmithRecipes`, `Document` in the item
//! table, `Perk` `perk_id`, `PerkScript`
//! `perk_id+perk_editor_name`, `PerkRecipe`
//! `perk_id+recipe_id`), the sketch link is
//! `Document.BlacksmithRecipeId` and the recipe text keys
//! are `UIName`/`UIDesc` (see `relations`), and when a
//! loaded vanilla recipe is picked as template its rows are
//! cloned shape-for-shape — unknown attributes and child
//! elements preserved, only ids/references/ingredients/
//! products/text keys substituted — so the generated rows
//! match the installed game version's exact spelling.
//! Without a template the minimal registry-known shape is
//! generated and the plan says so (warn, don't block): the
//! bundle still needs its in-game check either way.
//!
//! Flow: [`plan_recipe`] is a dry run naming every row,
//! file and localisation key plus every error/warning;
//! [`apply_plan`] mutates a loaded mod in memory with a
//! snapshot rollback if the generated bundle fails its
//! self-check; [`apply_to_folder`] is the headless form
//! (load, plan, folder backup, export through the normal
//! pipeline, folder checker, rollback on checker errors).

use crate::error::{Error, Result};
use crate::language::Language;
use crate::model::{AttrValue, Attribute, CarriedEntry, ItemEntry, ModData, ModItem};
use crate::util::{is_uuid, new_uuid};
use crate::xml::XmlNode;

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

/// Smithy tab a recipe lists under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RecipeCategory {
    ShortSword,
    LongSword,
    Axe,
    #[default]
    Other,
}

impl RecipeCategory {
    pub const ALL: [RecipeCategory; 4] = [
        RecipeCategory::ShortSword,
        RecipeCategory::LongSword,
        RecipeCategory::Axe,
        RecipeCategory::Other,
    ];
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            RecipeCategory::ShortSword => "ShortSword",
            RecipeCategory::LongSword => "LongSword",
            RecipeCategory::Axe => "Axe",
            RecipeCategory::Other => "Other",
        }
    }
    #[must_use]
    pub fn parse(text: &str) -> Option<RecipeCategory> {
        RecipeCategory::ALL
            .into_iter()
            .find(|c| c.as_str().eq_ignore_ascii_case(text.trim()))
    }
}

/// The blank on the anvil. `Custom` keeps a workpiece name
/// a future game version (or a template row) uses that this
/// build does not know yet — verbatim, never rejected.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Workpiece {
    #[default]
    Sword,
    Longsword,
    Axe,
    Horseshoe,
    Custom(String),
}

impl Workpiece {
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Workpiece::Sword => "sword",
            Workpiece::Longsword => "longsword",
            Workpiece::Axe => "axe",
            Workpiece::Horseshoe => "horseshoe",
            Workpiece::Custom(name) => name,
        }
    }
    #[must_use]
    pub fn parse(text: &str) -> Workpiece {
        match text.trim().to_ascii_lowercase().as_str() {
            "sword" => Workpiece::Sword,
            "longsword" => Workpiece::Longsword,
            "axe" => Workpiece::Axe,
            "horseshoe" => Workpiece::Horseshoe,
            _ => Workpiece::Custom(text.trim().to_owned()),
        }
    }
    /// The category a vanilla-shaped recipe pairs this
    /// workpiece with; a mismatch is a warning, not a block
    /// (a horseshoe under Axes may be exactly the joke).
    #[must_use]
    pub const fn usual_category(&self) -> Option<RecipeCategory> {
        match self {
            Workpiece::Sword => Some(RecipeCategory::ShortSword),
            Workpiece::Longsword => Some(RecipeCategory::LongSword),
            Workpiece::Axe => Some(RecipeCategory::Axe),
            Workpiece::Horseshoe => Some(RecipeCategory::Other),
            Workpiece::Custom(_) => None,
        }
    }
}

/// One ingredient: an item class id (GUID for vanilla/mod
/// items, verbatim otherwise) and a count that cannot be
/// zero — a zero-amount ingredient is unrepresentable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ingredient {
    pub item: String,
    pub amount: NonZeroU32,
}

/// One product: the item forged and the lowest workpiece
/// quality (0–100) that yields it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Product {
    pub item: String,
    pub threshold: u8,
}

impl Product {
    pub fn new(item: impl Into<String>, threshold: u32) -> std::result::Result<Product, String> {
        let threshold = u8::try_from(threshold)
            .ok()
            .filter(|t| *t <= 100)
            .ok_or_else(|| format!("product threshold {threshold} is outside 0..=100"))?;
        Ok(Product {
            item: item.into(),
            threshold,
        })
    }
}

/// Extra attributes per generated row, verbatim: the escape
/// hatch for shapes this builder does not model yet. They
/// win over generated defaults (except identity/reference
/// attributes, which the plan refuses to override — a
/// bundle whose sketch points elsewhere is not this recipe).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtraAttrs {
    pub recipe: BTreeMap<String, String>,
    pub document: BTreeMap<String, String>,
    pub perk: BTreeMap<String, String>,
    pub perk_script: BTreeMap<String, String>,
}

/// Which languages get localisation rows. `English` writes
/// English (plus any per-language texts in the spec) and
/// the plan notes the fallback; `All` additionally copies
/// the English text into every valid language so the name
/// shows everywhere until translated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocalizationScope {
    #[default]
    English,
    All,
}

/// One recipe to generate. Construct directly (GUI) or via
/// [`RecipeSpec::from_json`] (CLI); [`plan_recipe`] is
/// where cross-field and target-mod validation happens, so
/// a half-typed GUI form is representable and its problems
/// are listed, not hidden.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecipeSpec {
    /// `BlacksmithRecipe.Id`; empty derives `r_<slug>`.
    pub recipe_id: String,
    pub name: String,
    pub description: String,
    pub category: RecipeCategory,
    pub workpiece: Workpiece,
    pub min_skill: u32,
    /// Icon id shared by recipe/sketch; empty = template's
    /// or none.
    pub icon: String,
    pub ingredients: Vec<Ingredient>,
    pub products: Vec<Product>,
    /// Sketch `Document.Id` GUID; empty generates one at
    /// plan time (the plan names it, so a dry run is exact).
    pub document_id: String,
    /// Teaching perk GUID; empty generates one at plan time.
    pub perk_id: String,
    /// `perk_script.perk_editor_name`; empty derives slug.
    pub perk_editor_name: String,
    /// Recipe id to clone row shapes from, resolved by
    /// the caller against a loaded pool (vanilla or mod).
    pub template_recipe_id: Option<String>,
    pub localization_scope: LocalizationScope,
    /// Per-language (name, description) overrides by
    /// language identity spelling (`German`, `de`, …).
    pub localization: BTreeMap<String, (String, String)>,
    pub extra_attrs: ExtraAttrs,
}

/// `Knight's Sword!` -> `knight_s_sword`: lowercase ASCII
/// alphanumerics, everything else one `_`, no edge `_`.
#[must_use]
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    out
}

impl RecipeSpec {
    #[must_use]
    pub fn slug(&self) -> String {
        let slug = slugify(&self.name);
        if slug.is_empty() {
            "recipe".to_owned()
        } else {
            slug
        }
    }
    /// The recipe id this spec will generate (explicit, or
    /// derived `r_<slug>` like vanilla's `r_*` ids).
    #[must_use]
    pub fn resolved_recipe_id(&self) -> String {
        let id = self.recipe_id.trim();
        if id.is_empty() {
            format!("r_{}", self.slug())
        } else {
            id.to_owned()
        }
    }
    #[must_use]
    pub fn name_key(&self) -> String {
        format!("ui_nm_recipe_{}", self.slug())
    }
    #[must_use]
    pub fn desc_key(&self) -> String {
        format!("ui_in_recipe_{}", self.slug())
    }
    #[must_use]
    pub fn resolved_editor_name(&self) -> String {
        let name = self.perk_editor_name.trim();
        if name.is_empty() {
            self.slug()
        } else {
            name.to_owned()
        }
    }

    /// Parse the CLI JSON spec. Unknown keys are named
    /// errors (a typo must not silently drop a field);
    /// every field is optional except `name`, `ingredients`
    /// and `products`, which plan validation then checks.
    pub fn from_json(text: &str) -> std::result::Result<RecipeSpec, String> {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("recipe spec is not JSON: {e}"))?;
        let obj = value
            .as_object()
            .ok_or_else(|| "recipe spec must be a JSON object".to_owned())?;
        const KEYS: &[&str] = &[
            "recipe_id",
            "name",
            "description",
            "category",
            "workpiece",
            "min_skill",
            "icon",
            "ingredients",
            "products",
            "document_id",
            "perk_id",
            "perk_editor_name",
            "template_recipe_id",
            "localization_scope",
            "localization",
            "extra_attrs",
        ];
        for key in obj.keys() {
            if !KEYS.contains(&key.as_str()) {
                return Err(format!(
                    "unknown recipe spec key '{key}' (known: {})",
                    KEYS.join(", ")
                ));
            }
        }
        let text_of = |key: &str| -> std::result::Result<String, String> {
            match obj.get(key) {
                None | Some(serde_json::Value::Null) => Ok(String::new()),
                Some(serde_json::Value::String(s)) => Ok(s.clone()),
                Some(_) => Err(format!("recipe spec '{key}' must be a string")),
            }
        };
        let mut spec = RecipeSpec {
            recipe_id: text_of("recipe_id")?,
            name: text_of("name")?,
            description: text_of("description")?,
            icon: text_of("icon")?,
            document_id: text_of("document_id")?,
            perk_id: text_of("perk_id")?,
            perk_editor_name: text_of("perk_editor_name")?,
            ..RecipeSpec::default()
        };
        if let Some(category) = obj.get("category") {
            let category = category
                .as_str()
                .ok_or_else(|| "recipe spec 'category' must be a string".to_owned())?;
            spec.category = RecipeCategory::parse(category).ok_or_else(|| {
                format!("unknown category '{category}' (ShortSword, LongSword, Axe, Other)")
            })?;
        }
        if let Some(workpiece) = obj.get("workpiece") {
            let workpiece = workpiece
                .as_str()
                .ok_or_else(|| "recipe spec 'workpiece' must be a string".to_owned())?;
            spec.workpiece = Workpiece::parse(workpiece);
        }
        if let Some(skill) = obj.get("min_skill") {
            spec.min_skill = skill
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| "recipe spec 'min_skill' must be a whole number >= 0".to_owned())?;
        }
        if let Some(template) = obj.get("template_recipe_id") {
            spec.template_recipe_id = match template {
                serde_json::Value::Null => None,
                serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
                _ => return Err("recipe spec 'template_recipe_id' must be a string".into()),
            };
        }
        if let Some(scope) = obj.get("localization_scope") {
            spec.localization_scope = match scope.as_str() {
                Some("english") => LocalizationScope::English,
                Some("all") => LocalizationScope::All,
                _ => {
                    return Err(
                        "recipe spec 'localization_scope' must be \"english\" or \"all\"".into(),
                    );
                }
            };
        }
        spec.ingredients = parse_ingredients(obj.get("ingredients"))?;
        spec.products = parse_products(obj.get("products"))?;
        if let Some(localization) = obj.get("localization") {
            let localization = localization
                .as_object()
                .ok_or_else(|| "recipe spec 'localization' must be an object".to_owned())?;
            for (lang, texts) in localization {
                let texts = texts.as_object().ok_or_else(|| {
                    format!("recipe spec localization '{lang}' must be an object")
                })?;
                let get = |key: &str| -> std::result::Result<String, String> {
                    match texts.get(key) {
                        None => Ok(String::new()),
                        Some(serde_json::Value::String(s)) => Ok(s.clone()),
                        Some(_) => Err(format!(
                            "recipe spec localization '{lang}.{key}' must be a string"
                        )),
                    }
                };
                for key in texts.keys() {
                    if key != "name" && key != "description" {
                        return Err(format!(
                            "unknown recipe spec localization key '{lang}.{key}' (name, description)"
                        ));
                    }
                }
                spec.localization
                    .insert(lang.clone(), (get("name")?, get("description")?));
            }
        }
        if let Some(extra) = obj.get("extra_attrs") {
            let extra = extra
                .as_object()
                .ok_or_else(|| "recipe spec 'extra_attrs' must be an object".to_owned())?;
            for (row, attrs) in extra {
                let attrs = attrs
                    .as_object()
                    .ok_or_else(|| format!("recipe spec extra_attrs '{row}' must be an object"))?;
                let target = match row.as_str() {
                    "recipe" => &mut spec.extra_attrs.recipe,
                    "document" => &mut spec.extra_attrs.document,
                    "perk" => &mut spec.extra_attrs.perk,
                    "perk_script" => &mut spec.extra_attrs.perk_script,
                    _ => {
                        return Err(format!(
                            "unknown recipe spec extra_attrs row '{row}' (recipe, document, perk, perk_script)"
                        ));
                    }
                };
                for (name, value) in attrs {
                    let value = value.as_str().ok_or_else(|| {
                        format!("recipe spec extra_attrs '{row}.{name}' must be a string")
                    })?;
                    target.insert(name.clone(), value.to_owned());
                }
            }
        }
        Ok(spec)
    }

    /// The spec as JSON (GUI copy-out / CLI round-trip).
    #[must_use]
    pub fn to_json(&self) -> String {
        let extra = |map: &BTreeMap<String, String>| {
            serde_json::Value::Object(
                map.iter()
                    .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                    .collect(),
            )
        };
        serde_json::json!({
            "recipe_id": self.recipe_id,
            "name": self.name,
            "description": self.description,
            "category": self.category.as_str(),
            "workpiece": self.workpiece.as_str(),
            "min_skill": self.min_skill,
            "icon": self.icon,
            "ingredients": self.ingredients.iter().map(|i| serde_json::json!({
                "item": i.item, "amount": i.amount.get(),
            })).collect::<Vec<_>>(),
            "products": self.products.iter().map(|p| serde_json::json!({
                "item": p.item, "threshold": p.threshold,
            })).collect::<Vec<_>>(),
            "document_id": self.document_id,
            "perk_id": self.perk_id,
            "perk_editor_name": self.perk_editor_name,
            "template_recipe_id": self.template_recipe_id,
            "localization_scope": match self.localization_scope {
                LocalizationScope::English => "english",
                LocalizationScope::All => "all",
            },
            "localization": self.localization.iter().map(|(lang, (name, desc))| {
                (lang.clone(), serde_json::json!({"name": name, "description": desc}))
            }).collect::<serde_json::Map<_, _>>(),
            "extra_attrs": {
                "recipe": extra(&self.extra_attrs.recipe),
                "document": extra(&self.extra_attrs.document),
                "perk": extra(&self.extra_attrs.perk),
                "perk_script": extra(&self.extra_attrs.perk_script),
            },
        })
        .to_string()
    }
}

fn parse_ingredients(
    value: Option<&serde_json::Value>,
) -> std::result::Result<Vec<Ingredient>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let rows = value
        .as_array()
        .ok_or_else(|| "recipe spec 'ingredients' must be an array".to_owned())?;
    rows.iter()
        .enumerate()
        .map(|(i, row)| {
            let row = row
                .as_object()
                .ok_or_else(|| format!("recipe spec ingredients[{i}] must be an object"))?;
            for key in row.keys() {
                if key != "item" && key != "amount" {
                    return Err(format!(
                        "unknown recipe spec key 'ingredients[{i}].{key}' (item, amount)"
                    ));
                }
            }
            let item = row
                .get("item")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| format!("recipe spec ingredients[{i}].item must be a string"))?;
            let amount = row.get("amount").map_or(Ok(1), |a| {
                a.as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| {
                        format!("recipe spec ingredients[{i}].amount must be a whole number >= 1")
                    })
            })?;
            let amount = NonZeroU32::new(amount)
                .ok_or_else(|| format!("recipe spec ingredients[{i}].amount must be at least 1"))?;
            Ok(Ingredient {
                item: item.to_owned(),
                amount,
            })
        })
        .collect()
}

fn parse_products(value: Option<&serde_json::Value>) -> std::result::Result<Vec<Product>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let rows = value
        .as_array()
        .ok_or_else(|| "recipe spec 'products' must be an array".to_owned())?;
    rows.iter()
        .enumerate()
        .map(|(i, row)| {
            // A bare string is a product at threshold 0.
            if let Some(item) = row.as_str() {
                return Product::new(item, 0);
            }
            let row = row
                .as_object()
                .ok_or_else(|| format!("recipe spec products[{i}] must be an object or string"))?;
            for key in row.keys() {
                if key != "item" && key != "threshold" {
                    return Err(format!(
                        "unknown recipe spec key 'products[{i}].{key}' (item, threshold)"
                    ));
                }
            }
            let item = row
                .get("item")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| format!("recipe spec products[{i}].item must be a string"))?;
            let threshold = row.get("threshold").map_or(Ok(0), |t| {
                t.as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| format!("recipe spec products[{i}].threshold must be 0..=100"))
            })?;
            Product::new(item, threshold).map_err(|e| format!("recipe spec products[{i}]: {e}"))
        })
        .collect()
}

// ── Templates derived from loaded rows ────────────────────

/// Row shapes cloned from a loaded (vanilla or mod) recipe
/// bundle: the recipe row, the sketch pointing at it, and
/// the teaching perk rows linked to it when the pool has
/// them. Any part may be absent; generation falls back to
/// the registry-minimal shape for that part and warns.
#[derive(Debug, Clone, Default)]
pub struct RecipeTemplate {
    pub source_recipe_id: String,
    pub recipe: Option<ModItem>,
    pub document: Option<ModItem>,
    pub perk: Option<ModItem>,
    pub perk_script: Option<ModItem>,
    pub perk_recipe: Option<ModItem>,
}

/// One template choice for a picker: recipe id + the
/// recipe row's own label attributes when present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateChoice {
    pub recipe_id: String,
    pub label: String,
}

/// Every `BlacksmithRecipe` row in a loaded pool, sorted
/// by id (deterministic picker order at any pool size).
#[must_use]
pub fn template_choices(items: &[ModItem]) -> Vec<TemplateChoice> {
    let mut choices: Vec<TemplateChoice> = items
        .iter()
        .filter(|i| i.entry.class == "BlacksmithRecipe")
        .map(|i| TemplateChoice {
            recipe_id: i.id.clone(),
            label: i
                .attr_string("UIName")
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| i.id.clone()),
        })
        .collect();
    choices.sort_by(|a, b| a.recipe_id.cmp(&b.recipe_id));
    choices.dedup_by(|a, b| a.recipe_id == b.recipe_id);
    choices
}

/// Assemble the template bundle for `recipe_id` from a
/// loaded pool. Links followed: `Document.
/// BlacksmithRecipeId`, `perk_recipe.recipe_id`, the
/// recipe row's own perk reference attribute when it
/// carries a perk GUID, then `perk_script.perk_id`.
/// `None` when the pool has no such recipe row.
#[must_use]
pub fn template_from_pool(items: &[ModItem], recipe_id: &str) -> Option<RecipeTemplate> {
    let recipe = items
        .iter()
        .find(|i| i.entry.class == "BlacksmithRecipe" && i.id == recipe_id)?
        .clone();
    let document = items
        .iter()
        .find(|i| {
            i.entry.class == "Document"
                && i.attr_string("BlacksmithRecipeId").as_deref() == Some(recipe_id)
        })
        .cloned();
    let perk_recipe = items
        .iter()
        .find(|i| {
            i.entry.class == "PerkRecipe"
                && i.attr_string("recipe_id").as_deref() == Some(recipe_id)
        })
        .cloned();
    let perk_id = perk_recipe
        .as_ref()
        .and_then(|r| r.attr_string("perk_id"))
        .or_else(|| {
            recipe
                .attributes()
                .iter()
                .find(|a| {
                    matches!(
                        a.name,
                        "PerkId" | "perk_id" | "Perk" | "TeachingPerkId" | "RequiredPerkId"
                    )
                })
                .map(Attribute::serialize)
                .filter(|v| is_uuid(v))
        });
    let perk = perk_id.as_ref().and_then(|id| {
        items
            .iter()
            .find(|i| i.entry.class == "Perk" && &i.id == id)
            .cloned()
    });
    let perk_script = perk_id.as_ref().and_then(|id| {
        items
            .iter()
            .find(|i| {
                i.entry.class == "PerkScript"
                    && i.attr_string("perk_id").as_deref() == Some(id.as_str())
            })
            .cloned()
    });
    Some(RecipeTemplate {
        source_recipe_id: recipe_id.to_owned(),
        recipe: Some(recipe),
        document,
        perk,
        perk_script,
        perk_recipe,
    })
}

/// Child elements of a tree row (`Ingredient[0]`, …),
/// de-indexed tags, in row order.
fn child_nodes(item: &ModItem) -> Vec<XmlNode> {
    item.attributes()
        .iter()
        .filter_map(|a| match &a.value {
            AttrValue::XmlNode(node) => {
                let mut node = node.clone();
                node.tag = node.tag.split('[').next().unwrap_or(&node.tag).to_owned();
                for child in &mut node.children {
                    child.tag = child.tag.split('[').next().unwrap_or(&child.tag).to_owned();
                }
                Some(node)
            }
            _ => None,
        })
        .collect()
}

fn is_ingredient_child(tag: &str) -> bool {
    crate::util::contains_ignore_case(tag, "ingredient")
}

fn is_product_child(tag: &str) -> bool {
    ["product", "result", "output"]
        .iter()
        .any(|word| crate::util::contains_ignore_case(tag, word))
}

/// The attribute of a child element that names the item:
/// an id-shaped name, else a GUID-valued attribute, else
/// `Name` (the registry fixture shape).
fn child_item_attr(node: &XmlNode) -> Option<String> {
    const NAMES: &[&str] = &[
        "ItemId", "item_id", "Item", "item", "Id", "id", "GUID", "Guid", "ClassId",
    ];
    for name in NAMES {
        if node.attr(name).is_some() {
            return Some((*name).to_owned());
        }
    }
    node.attrs
        .iter()
        .find(|(_, v)| is_uuid(v))
        .map(|(n, _)| n.clone())
        .or_else(|| node.attr("Name").map(|_| "Name".to_owned()))
}

fn child_amount_attr(node: &XmlNode) -> Option<String> {
    const NAMES: &[&str] = &["Amount", "amount", "Count", "count", "Quantity", "quantity"];
    NAMES
        .iter()
        .find(|name| node.attr(name).is_some())
        .map(|name| (*name).to_owned())
}

fn child_threshold_attr(node: &XmlNode) -> Option<String> {
    const NAMES: &[&str] = &["Threshold", "threshold", "MinQuality", "Quality", "quality"];
    NAMES
        .iter()
        .find(|name| node.attr(name).is_some())
        .map(|name| (*name).to_owned())
}

/// A starting spec cloned from a template: category,
/// workpiece, skill, icon, ingredients and products read
/// back out of the template rows (best-effort by attribute
/// alias; unknown spellings stay in the cloned shape at
/// generation time even when the form cannot show them).
/// Ids are left blank so the clone gets fresh ones; the
/// name starts as the template's `UIName` key text-less
/// slug so the user renames it deliberately.
#[must_use]
pub fn spec_from_template(template: &RecipeTemplate) -> RecipeSpec {
    let mut spec = RecipeSpec {
        template_recipe_id: Some(template.source_recipe_id.clone()),
        ..RecipeSpec::default()
    };
    let Some(recipe) = &template.recipe else {
        return spec;
    };
    let attr = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| recipe.attr_string(name))
            .filter(|v| !v.is_empty())
    };
    if let Some(parsed) =
        attr(&["Category", "category"]).and_then(|category| RecipeCategory::parse(&category))
    {
        spec.category = parsed;
    }
    if let Some(workpiece) = attr(&["Workpiece", "workpiece", "WorkPiece"]) {
        spec.workpiece = Workpiece::parse(&workpiece);
    }
    if let Some(skill) = attr(&["MinSkill", "min_skill", "MinCraftsmanship", "Skill"]) {
        spec.min_skill = skill.trim().parse().unwrap_or(0);
    }
    spec.icon = attr(&["IconId", "Icon", "icon_id", "icon"]).unwrap_or_default();
    for child in child_nodes(recipe) {
        let Some(item_attr) = child_item_attr(&child) else {
            continue;
        };
        let Some(item) = child.attr(&item_attr).filter(|v| !v.is_empty()) else {
            continue;
        };
        if is_ingredient_child(&child.tag) {
            let amount = child_amount_attr(&child)
                .and_then(|name| child.attr(&name).and_then(|v| v.trim().parse::<u32>().ok()))
                .and_then(NonZeroU32::new)
                .unwrap_or(NonZeroU32::MIN);
            spec.ingredients.push(Ingredient {
                item: item.to_owned(),
                amount,
            });
        } else if is_product_child(&child.tag) {
            let threshold = child_threshold_attr(&child)
                .and_then(|name| child.attr(&name).and_then(|v| v.trim().parse::<u32>().ok()))
                .unwrap_or(0);
            if let Ok(product) = Product::new(item, threshold) {
                spec.products.push(product);
            }
        }
    }
    spec
}

// ── Plan ──────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeIssue {
    pub severity: IssueSeverity,
    pub message: String,
}

impl RecipeIssue {
    const fn error(message: String) -> RecipeIssue {
        RecipeIssue {
            severity: IssueSeverity::Error,
            message,
        }
    }
    const fn warning(message: String) -> RecipeIssue {
        RecipeIssue {
            severity: IssueSeverity::Warning,
            message,
        }
    }
}

/// One generated table row plus where export will write it
/// (patch-table inner path, `__<modid>` suffix applied).
#[derive(Debug, Clone)]
pub struct PlannedRow {
    pub item: ModItem,
    pub inner_path: String,
}

/// A dry-run plan: every row, localisation entry and file
/// the build will create, with errors (blocking: collisions
/// and invalid references, named) and warnings (everything
/// else — warn-don't-block). Applying a plan with errors
/// refuses; the plan itself is always producible so a GUI
/// form can show live validation.
#[derive(Debug, Clone)]
pub struct RecipePlan {
    pub spec: RecipeSpec,
    pub recipe_id: String,
    pub document_id: String,
    pub perk_id: String,
    pub rows: Vec<PlannedRow>,
    /// `(language, key, text)` in generation order.
    pub localization: Vec<(Language, String, String)>,
    pub issues: Vec<RecipeIssue>,
    /// Provenance text naming the spec, template source and
    /// every generated row/file/key.
    pub provenance: String,
}

impl RecipePlan {
    pub fn errors(&self) -> impl Iterator<Item = &RecipeIssue> {
        self.issues
            .iter()
            .filter(|i| i.severity == IssueSeverity::Error)
    }
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.errors().next().is_some()
    }
    /// Human-readable dry run: rows, files, keys, issues.
    #[must_use]
    pub fn to_text(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        let _ = writeln!(
            out,
            "Blacksmith recipe {} ({})",
            self.recipe_id, self.spec.name
        );
        for row in &self.rows {
            let _ = writeln!(
                out,
                "  row {} {} -> Data/{}",
                row.item.entry.class, row.item.id, row.inner_path
            );
        }
        for (lang, key, text) in &self.localization {
            let _ = writeln!(
                out,
                "  localisation {} {key} = {text:?} -> Localization/{}_xml/text__<modid>.xml",
                lang.name(),
                lang.pak_stem()
            );
        }
        for issue in &self.issues {
            let kind = match issue.severity {
                IssueSeverity::Error => "error",
                IssueSeverity::Warning => "warning",
            };
            let _ = writeln!(out, "  {kind}: {}", issue.message);
        }
        out
    }
}

/// Inner table paths (vanilla layout; export renames the
/// file to `<stem>__<modid>.xml`, the patch-table shape
/// the game loads).
mod inner {
    pub const DOCUMENT: &str = "Libs/Tables/item/item.xml";
    pub const RECIPE: &str = "Libs/Tables/minigame/BlacksmithRecipes.xml";
    pub const PERK: &str = "Libs/Tables/rpg/perk.xml";
    pub const PERK_SCRIPT: &str = "Libs/Tables/rpg/perk_script.xml";
    pub const PERK_RECIPE: &str = "Libs/Tables/rpg/perk_recipe.xml";
}

/// Patch-table form of an inner path for `mod_id`:
/// `Libs/Tables/rpg/perk.xml` -> `.../perk__<modid>.xml`.
fn patch_inner(inner_path: &str, mod_id: &str) -> String {
    let (dir, file) = inner_path.rfind('/').map_or(("", inner_path), |i| {
        (&inner_path[..=i], &inner_path[i + 1..])
    });
    let stem = file.strip_suffix(".xml").unwrap_or(file);
    format!("{dir}{stem}__{mod_id}.xml")
}

fn entry(class: &str) -> &'static ItemEntry {
    ItemEntry::by_class(class).expect("registry class")
}

/// Attributes of a template row with identity/reference
/// substitutions applied: exact old-id values become the
/// new ids, so cloned shapes keep pointing at the bundle.
fn cloned_attrs(template: &ModItem, substitutions: &[(&str, &str)]) -> Vec<Attribute> {
    template
        .attributes()
        .iter()
        .filter(|a| !matches!(a.value, AttrValue::XmlNode(_)))
        .map(|a| {
            let mut value = a.serialize();
            for (old, new) in substitutions {
                if !old.is_empty() && value == *old {
                    value.clear();
                    value.push_str(new);
                }
            }
            Attribute::create(a.name, &value)
        })
        .collect()
}

fn set_attr(attrs: &mut Vec<Attribute>, name: &str, value: &str) {
    match attrs.iter_mut().find(|a| a.name == name) {
        Some(slot) => *slot = Attribute::create(name, value),
        None => attrs.push(Attribute::create(name, value)),
    }
}

/// Set the first present alias, or add `canonical`.
fn set_attr_alias(attrs: &mut Vec<Attribute>, aliases: &[&str], canonical: &str, value: &str) {
    if let Some(name) = aliases
        .iter()
        .find(|name| attrs.iter().any(|a| a.name == **name))
    {
        set_attr(attrs, name, value);
    } else {
        set_attr(attrs, canonical, value);
    }
}

fn apply_extra(
    attrs: &mut Vec<Attribute>,
    extra: &BTreeMap<String, String>,
    protected: &[&str],
    row_label: &str,
    issues: &mut Vec<RecipeIssue>,
) {
    for (name, value) in extra {
        if protected.contains(&name.as_str()) {
            issues.push(RecipeIssue::error(format!(
                "extra_attrs {row_label}.{name} would override the generated identity/reference; remove it"
            )));
        } else {
            set_attr(attrs, name, value);
        }
    }
}

/// Tree-child attributes for the recipe row: template
/// ingredient/product child shapes cloned per spec entry,
/// other template children preserved verbatim. Without a
/// template shape, the registry-fixture shape
/// (`<Ingredient Name Amount/>` generalised to the item id)
/// is generated and the caller warns.
fn recipe_children(
    spec: &RecipeSpec,
    template: Option<&ModItem>,
    issues: &mut Vec<RecipeIssue>,
) -> Vec<Attribute> {
    let template_children = template.map(child_nodes).unwrap_or_default();
    let ingredient_shape = template_children
        .iter()
        .find(|c| is_ingredient_child(&c.tag))
        .cloned();
    let product_shape = template_children
        .iter()
        .find(|c| is_product_child(&c.tag))
        .cloned();
    if template.is_some() && ingredient_shape.is_none() && !spec.ingredients.is_empty() {
        issues.push(RecipeIssue::warning(
            "template recipe has no ingredient child elements; generated <Ingredient> children in the fixture shape — check against vanilla data".into(),
        ));
    }
    if template.is_some() && product_shape.is_none() && !spec.products.is_empty() {
        issues.push(RecipeIssue::warning(
            "template recipe has no product child elements; generated <Product> children — check against vanilla data".into(),
        ));
    }
    let mut children: Vec<XmlNode> = Vec::new();
    for ingredient in &spec.ingredients {
        let mut node = ingredient_shape.clone().unwrap_or_else(|| {
            let mut node = XmlNode::new("Ingredient");
            node.set_attr("ItemId", "");
            node.set_attr("Amount", "1");
            node
        });
        let item_attr = child_item_attr(&node).unwrap_or_else(|| "ItemId".to_owned());
        node.set_attr(&item_attr, &ingredient.item);
        let amount_attr = child_amount_attr(&node).unwrap_or_else(|| "Amount".to_owned());
        node.set_attr(&amount_attr, ingredient.amount.get().to_string());
        children.push(node);
    }
    for product in &spec.products {
        let mut node = product_shape.clone().unwrap_or_else(|| {
            let mut node = XmlNode::new("Product");
            node.set_attr("ItemId", "");
            node.set_attr("Threshold", "0");
            node
        });
        let item_attr = child_item_attr(&node).unwrap_or_else(|| "ItemId".to_owned());
        node.set_attr(&item_attr, &product.item);
        let threshold_attr = child_threshold_attr(&node).unwrap_or_else(|| "Threshold".to_owned());
        node.set_attr(&threshold_attr, product.threshold.to_string());
        children.push(node);
    }
    // Non-ingredient/product template children (notes,
    // step shapes, …) carry over untouched.
    children.extend(
        template_children
            .into_iter()
            .filter(|c| !is_ingredient_child(&c.tag) && !is_product_child(&c.tag)),
    );
    // Index duplicate sibling tags the way load does, so
    // export de-indexes back to the same document.
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for child in &children {
        *counts.entry(child.tag.clone()).or_default() += 1;
    }
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    children
        .into_iter()
        .map(|mut child| {
            let name = if counts.get(&child.tag).copied().unwrap_or(0) > 1 {
                let index = seen.entry(child.tag.clone()).or_default();
                let name = format!("{}[{}]", child.tag, index);
                *index += 1;
                name
            } else {
                child.tag.clone()
            };
            child.tag.clone_from(&name);
            Attribute {
                name: crate::model::intern(&name),
                value: AttrValue::XmlNode(child),
            }
        })
        .collect()
}

/// Build the dry-run plan for generating `spec` into
/// `target`. `known_items` is the loaded pool ingredient/
/// product references validate against (base game +
/// already-loaded mods, target included when loaded); `None` — or an empty pool — means
/// references are named unverified in a warning instead of
/// guessed at. `template` clones vanilla row shapes (see
/// [`template_from_pool`]); without one the
/// registry-minimal shape is generated with a warning.
#[must_use]
pub fn plan_recipe(
    spec: &RecipeSpec,
    target: &ModData,
    known_items: Option<&[&ModItem]>,
    template: Option<&RecipeTemplate>,
) -> RecipePlan {
    let mut issues: Vec<RecipeIssue> = Vec::new();
    let recipe_id = spec.resolved_recipe_id();
    let document_id = if spec.document_id.trim().is_empty() {
        new_uuid()
    } else {
        spec.document_id.trim().to_owned()
    };
    let perk_id = if spec.perk_id.trim().is_empty() {
        new_uuid()
    } else {
        spec.perk_id.trim().to_owned()
    };

    // ── Spec validation (errors block, warnings don't) ──
    if spec.name.trim().is_empty() {
        issues.push(RecipeIssue::error("recipe name is empty".into()));
    }
    if !recipe_id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        || recipe_id.is_empty()
    {
        issues.push(RecipeIssue::error(format!(
            "recipe id '{recipe_id}' may only contain letters, digits, '_', '-' and '.'"
        )));
    }
    if !is_uuid(&document_id) {
        issues.push(RecipeIssue::error(format!(
            "document_id '{document_id}' is not a GUID"
        )));
    }
    if !is_uuid(&perk_id) {
        issues.push(RecipeIssue::error(format!(
            "perk_id '{perk_id}' is not a GUID"
        )));
    }
    if spec.ingredients.is_empty() {
        issues.push(RecipeIssue::error(
            "recipe has no ingredients; add at least one".into(),
        ));
    }
    if spec.products.is_empty() {
        issues.push(RecipeIssue::error(
            "recipe has no products; add at least one".into(),
        ));
    }
    for (label, ids) in [
        (
            "ingredient",
            spec.ingredients
                .iter()
                .map(|i| i.item.trim())
                .collect::<Vec<_>>(),
        ),
        (
            "product",
            spec.products
                .iter()
                .map(|p| p.item.trim())
                .collect::<Vec<_>>(),
        ),
    ] {
        for (index, id) in ids.iter().enumerate() {
            if id.is_empty() {
                issues.push(RecipeIssue::error(format!(
                    "{label} {} has no item id",
                    index + 1
                )));
            } else if ids[..index].contains(id) {
                issues.push(RecipeIssue::error(format!(
                    "{label} '{id}' is listed twice; merge the amounts"
                )));
            }
        }
    }
    if spec.description.trim().is_empty() {
        issues.push(RecipeIssue::warning(
            "description is empty; the smithy will show a blank recipe text".into(),
        ));
    }
    if spec.min_skill > 30 {
        issues.push(RecipeIssue::warning(format!(
            "min_skill {} is above the usual craftsmanship range",
            spec.min_skill
        )));
    }
    if let Some(usual) = spec.workpiece.usual_category()
        && usual != spec.category
    {
        issues.push(RecipeIssue::warning(format!(
            "workpiece '{}' usually lists under {}, not {}",
            spec.workpiece.as_str(),
            usual.as_str(),
            spec.category.as_str()
        )));
    }
    if template.is_none() {
        issues.push(RecipeIssue::warning(
            "no template: rows use the registry-minimal shape; picking a loaded vanilla or mod recipe as template clones its exact shape instead".into(),
        ));
    } else if let Some(template) = template {
        for (label, present) in [
            ("sketch Document", template.document.is_some()),
            ("teaching perk", template.perk.is_some()),
            ("perk_script", template.perk_script.is_some()),
        ] {
            if !present {
                issues.push(RecipeIssue::warning(format!(
                    "template {} has no linked {label} row in the loaded pool; that row uses the registry-minimal shape",
                    template.source_recipe_id
                )));
            }
        }
    }

    // ── Reference validation against the loaded pool ──
    let known: &[&ModItem] = known_items.unwrap_or(&[]);
    if known.is_empty() {
        issues.push(RecipeIssue::warning(
            "ingredient/product references are unverified: no item pool is loaded (load base-game data to check them)".into(),
        ));
    } else {
        for (label, id) in spec
            .ingredients
            .iter()
            .map(|i| ("ingredient", i.item.trim()))
            .chain(spec.products.iter().map(|p| ("product", p.item.trim())))
        {
            if !id.is_empty() && !known.iter().any(|item| item.id == id) {
                issues.push(RecipeIssue::error(format!(
                    "{label} item '{id}' is not in the loaded item pool"
                )));
            }
        }
    }

    // ── Collision checks (target mod + known pool) ──
    let editor_name = spec.resolved_editor_name();
    let planned_ids: [(&str, String); 5] = [
        ("BlacksmithRecipe", recipe_id.clone()),
        ("Document", document_id.clone()),
        ("Perk", perk_id.clone()),
        ("PerkScript", format!("{perk_id}+{editor_name}")),
        ("PerkRecipe", format!("{perk_id}+{recipe_id}")),
    ];
    for (class, id) in &planned_ids {
        if target
            .items
            .iter()
            .any(|item| item.entry.class == *class && &item.id == id)
        {
            issues.push(RecipeIssue::error(format!(
                "target mod {} already has a {class} row '{id}'; pick another id/name",
                target.id
            )));
        }
    }
    // A recipe/document/perk id the loaded pool already
    // knows would shadow vanilla (or another mod's row).
    for (class, id) in &planned_ids[..=2] {
        if known
            .iter()
            .any(|item| item.entry.class == *class && &item.id == id)
        {
            issues.push(RecipeIssue::error(format!(
                "{class} id '{id}' already exists in the loaded pool; pick another id/name"
            )));
        }
    }

    // ── Row generation ──
    let substitutions: Vec<(&str, &str)> = template
        .map(|t| {
            let mut subs = vec![(t.source_recipe_id.as_str(), recipe_id.as_str())];
            if let Some(document) = &t.document {
                subs.push((document.id.as_str(), document_id.as_str()));
            }
            if let Some(perk) = &t.perk {
                subs.push((perk.id.as_str(), perk_id.as_str()));
            }
            subs
        })
        .unwrap_or_default();
    let name_key = spec.name_key();
    let desc_key = spec.desc_key();
    let mut rows: Vec<PlannedRow> = Vec::new();
    let mut planned = |item: ModItem, inner_path: &str| {
        rows.push(PlannedRow {
            inner_path: patch_inner(inner_path, &target.id),
            item,
        });
    };

    // Recipe row.
    {
        let mut attrs = template
            .and_then(|t| t.recipe.as_ref())
            .map(|row| cloned_attrs(row, &substitutions))
            .unwrap_or_default();
        set_attr(&mut attrs, "Id", &recipe_id);
        set_attr(&mut attrs, "UIName", &name_key);
        set_attr(&mut attrs, "UIDesc", &desc_key);
        set_attr_alias(
            &mut attrs,
            &["Category", "category"],
            "Category",
            spec.category.as_str(),
        );
        set_attr_alias(
            &mut attrs,
            &["Workpiece", "workpiece", "WorkPiece"],
            "Workpiece",
            spec.workpiece.as_str(),
        );
        set_attr_alias(
            &mut attrs,
            &["MinSkill", "min_skill", "MinCraftsmanship"],
            "MinSkill",
            &spec.min_skill.to_string(),
        );
        set_attr_alias(
            &mut attrs,
            &[
                "PerkId",
                "perk_id",
                "Perk",
                "TeachingPerkId",
                "RequiredPerkId",
            ],
            "PerkId",
            &perk_id,
        );
        if !spec.icon.trim().is_empty() {
            set_attr_alias(
                &mut attrs,
                &["IconId", "Icon", "icon_id", "icon"],
                "IconId",
                spec.icon.trim(),
            );
        }
        apply_extra(
            &mut attrs,
            &spec.extra_attrs.recipe,
            &["Id", "UIName", "UIDesc", "PerkId", "perk_id"],
            "recipe",
            &mut issues,
        );
        attrs.extend(recipe_children(
            spec,
            template.and_then(|t| t.recipe.as_ref()),
            &mut issues,
        ));
        planned(
            ModItem::with_attributes(
                entry("BlacksmithRecipe"),
                recipe_id.clone(),
                inner::RECIPE,
                attrs,
            ),
            inner::RECIPE,
        );
    };
    // Sketch Document row.
    {
        let mut attrs = template
            .and_then(|t| t.document.as_ref())
            .map(|row| cloned_attrs(row, &substitutions))
            .unwrap_or_default();
        set_attr(&mut attrs, "Id", &document_id);
        set_attr(&mut attrs, "BlacksmithRecipeId", &recipe_id);
        set_attr_alias(&mut attrs, &["UIName"], "UIName", &name_key);
        set_attr_alias(&mut attrs, &["UIDesc"], "UIDesc", &desc_key);
        if attrs.iter().all(|a| a.name != "Name") {
            set_attr(&mut attrs, "Name", &format!("sketch_{}", spec.slug()));
        }
        if !spec.icon.trim().is_empty() {
            set_attr_alias(
                &mut attrs,
                &["IconId", "Icon", "icon_id", "icon"],
                "IconId",
                spec.icon.trim(),
            );
        }
        apply_extra(
            &mut attrs,
            &spec.extra_attrs.document,
            &["Id", "BlacksmithRecipeId"],
            "document",
            &mut issues,
        );
        planned(
            ModItem::with_attributes(
                entry("Document"),
                document_id.clone(),
                inner::DOCUMENT,
                attrs,
            ),
            inner::DOCUMENT,
        );
    };
    // Teaching perk row (hidden, never level-granted: the
    // sketch teaches it, like vanilla recipe perks).
    {
        let mut attrs = template
            .and_then(|t| t.perk.as_ref())
            .map(|row| cloned_attrs(row, &substitutions))
            .unwrap_or_default();
        set_attr(&mut attrs, "perk_id", &perk_id);
        set_attr(
            &mut attrs,
            "perk_name",
            &format!("Blacksmith recipe - {}", spec.name.trim()),
        );
        set_attr_alias(&mut attrs, &["perk_ui_name"], "perk_ui_name", &name_key);
        set_attr_alias(&mut attrs, &["perk_ui_desc"], "perk_ui_desc", &desc_key);
        if attrs.iter().all(|a| a.name != "autolearnable") {
            set_attr(&mut attrs, "autolearnable", "false");
        }
        if attrs.iter().all(|a| a.name != "visibility") {
            set_attr(&mut attrs, "visibility", "0");
        }
        apply_extra(
            &mut attrs,
            &spec.extra_attrs.perk,
            &["perk_id"],
            "perk",
            &mut issues,
        );
        planned(
            ModItem::with_attributes(entry("Perk"), perk_id.clone(), inner::PERK, attrs),
            inner::PERK,
        );
    };
    // perk_script row.
    {
        let mut attrs = template
            .and_then(|t| t.perk_script.as_ref())
            .map(|row| cloned_attrs(row, &substitutions))
            .unwrap_or_default();
        set_attr(&mut attrs, "perk_id", &perk_id);
        set_attr(&mut attrs, "perk_editor_name", &editor_name);
        apply_extra(
            &mut attrs,
            &spec.extra_attrs.perk_script,
            &["perk_id", "perk_editor_name"],
            "perk_script",
            &mut issues,
        );
        planned(
            ModItem::with_attributes(
                entry("PerkScript"),
                format!("{perk_id}+{editor_name}"),
                inner::PERK_SCRIPT,
                attrs,
            ),
            inner::PERK_SCRIPT,
        );
    };
    // perk_recipe only when the template carries one: its
    // vanilla link shape is then proven for this game
    // version; inventing it without a template is not.
    if let Some(template_row) = template.and_then(|t| t.perk_recipe.as_ref()) {
        let mut attrs = cloned_attrs(template_row, &substitutions);
        set_attr(&mut attrs, "perk_id", &perk_id);
        set_attr(&mut attrs, "recipe_id", &recipe_id);
        planned(
            ModItem::with_attributes(
                entry("PerkRecipe"),
                format!("{perk_id}+{recipe_id}"),
                inner::PERK_RECIPE,
                attrs,
            ),
            inner::PERK_RECIPE,
        );
    }

    // ── Localisation rows ──
    let mut localization: Vec<(Language, String, String)> = Vec::new();
    let mut push_lang = |lang: Language, name: &str, desc: &str| {
        localization.push((lang, name_key.clone(), name.to_owned()));
        localization.push((lang, desc_key.clone(), desc.to_owned()));
    };
    push_lang(Language::ENGLISH, spec.name.trim(), spec.description.trim());
    let mut translated: Vec<Language> = Vec::new();
    for (identity, (name, desc)) in &spec.localization {
        match Language::from_any(identity) {
            Some(lang) if lang == Language::ENGLISH => {
                issues.push(RecipeIssue::warning(
                    "localization override for English ignored; the spec name/description are the English text".into(),
                ));
            }
            Some(lang) => {
                translated.push(lang);
                push_lang(
                    lang,
                    if name.trim().is_empty() {
                        spec.name.trim()
                    } else {
                        name.trim()
                    },
                    if desc.trim().is_empty() {
                        spec.description.trim()
                    } else {
                        desc.trim()
                    },
                );
            }
            None => issues.push(RecipeIssue::error(format!(
                "localization language '{identity}' is not a known game language"
            ))),
        }
    }
    match spec.localization_scope {
        LocalizationScope::English => {
            if translated.is_empty() {
                issues.push(RecipeIssue::warning(
                    "localisation is English-only; other languages fall back to the English text or the key until translated (localization_scope \"all\" copies English everywhere)".into(),
                ));
            }
        }
        LocalizationScope::All => {
            for lang in Language::valid() {
                if lang != Language::ENGLISH && !translated.contains(&lang) {
                    push_lang(lang, spec.name.trim(), spec.description.trim());
                }
            }
        }
    }
    for (lang, key, text) in &localization {
        if let Some(existing) = target.localizations.get(lang).and_then(|map| map.get(key)) {
            if existing == text {
                issues.push(RecipeIssue::warning(format!(
                    "target mod already defines {key} ({}) with the same text",
                    lang.name()
                )));
            } else {
                issues.push(RecipeIssue::error(format!(
                    "target mod already defines {key} ({}) as {existing:?}; rename the recipe or remove that row",
                    lang.name()
                )));
            }
        }
    }

    let provenance = {
        use std::fmt::Write as _;
        let mut out = String::new();
        let _ = writeln!(
            out,
            "Blacksmith recipe {recipe_id} ({:?}) generated by ModForge recipe builder",
            spec.name.trim()
        );
        match template {
            Some(template) => {
                let _ = writeln!(
                    out,
                    "Template: vanilla/loaded recipe {} (row shapes cloned)",
                    template.source_recipe_id
                );
            }
            None => {
                let _ = writeln!(out, "Template: none (registry-minimal row shapes)");
            }
        }
        let _ = writeln!(out, "Sketch Document: {document_id}");
        let _ = writeln!(
            out,
            "Teaching perk: {perk_id} (perk_script editor name {editor_name})"
        );
        for row in &rows {
            let _ = writeln!(
                out,
                "Row {} {} -> Data/{}",
                row.item.entry.class, row.item.id, row.inner_path
            );
        }
        for (lang, key, _) in &localization {
            let _ = writeln!(out, "Localisation {} {key}", lang.name());
        }
        out
    };

    RecipePlan {
        spec: spec.clone(),
        recipe_id,
        document_id,
        perk_id,
        rows,
        localization,
        issues,
        provenance,
    }
}

/// Self-check of a generated bundle inside its target mod:
/// every planned row present exactly once, cross-references
/// resolve inside the bundle, English keys defined, and
/// each row round-trips through the table XML writer/parser.
/// Returns problem descriptions; empty = bundle is sound.
#[must_use]
pub fn validate_bundle(target: &ModData, plan: &RecipePlan) -> Vec<String> {
    let mut problems = Vec::new();
    for row in &plan.rows {
        let count = target
            .items
            .iter()
            .filter(|i| i.entry.class == row.item.entry.class && i.id == row.item.id)
            .count();
        if count != 1 {
            problems.push(format!(
                "{} row '{}' appears {count} times in the target mod",
                row.item.entry.class, row.item.id
            ));
        }
        let text = crate::services::item_to_xml_text(&row.item);
        match crate::services::items_from_xml_text(&text, &row.item) {
            Ok(parsed) if parsed.items.len() == 1 => {}
            Ok(parsed) => problems.push(format!(
                "{} row '{}' round-trips to {} rows",
                row.item.entry.class,
                row.item.id,
                parsed.items.len()
            )),
            Err(e) => problems.push(format!(
                "{} row '{}' does not round-trip: {e}",
                row.item.entry.class, row.item.id
            )),
        }
    }
    let find = |class: &str, id: &str| {
        target
            .items
            .iter()
            .find(|i| i.entry.class == class && i.id == id)
    };
    if let Some(document) = find("Document", &plan.document_id)
        && document.attr_string("BlacksmithRecipeId").as_deref() != Some(plan.recipe_id.as_str())
    {
        problems.push("sketch Document does not reference the recipe".into());
    }
    if find("BlacksmithRecipe", &plan.recipe_id).is_none() {
        problems.push("recipe row is missing".into());
    }
    if find("Perk", &plan.perk_id).is_none() {
        problems.push("teaching perk row is missing".into());
    }
    let english = target.localizations.get(&Language::ENGLISH);
    // Keys from the recipe row itself: text-view edits
    // may have renamed UIName/UIDesc away from the
    // spec-derived keys.
    let recipe_row = plan
        .rows
        .iter()
        .find(|row| row.item.entry.class == "BlacksmithRecipe");
    let keys = [
        recipe_row
            .and_then(|row| row.item.attr_string("UIName"))
            .unwrap_or_else(|| plan.spec.name_key()),
        recipe_row
            .and_then(|row| row.item.attr_string("UIDesc"))
            .unwrap_or_else(|| plan.spec.desc_key()),
    ];
    for key in keys {
        if english.and_then(|map| map.get(&key)).is_none() {
            problems.push(format!("English localisation key {key} is not defined"));
        }
    }
    problems
}

/// Result of applying a plan to a loaded mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedRecipe {
    pub recipe_id: String,
    pub rows_added: usize,
    pub localization_added: usize,
}

/// Apply a plan to a loaded mod in memory. Refuses a plan
/// with errors and a metadata-only mod (its empty pools are
/// "not loaded", never "empty" — adding rows there would
/// export a partial mod). On a bundle self-check failure
/// the mod is restored from the pre-apply snapshot.
pub fn apply_plan(target: &mut ModData, plan: &RecipePlan) -> Result<AppliedRecipe> {
    if plan.has_errors() {
        let errors: Vec<&str> = plan.errors().map(|e| e.message.as_str()).collect();
        return Err(Error::msg(format!(
            "recipe plan has {} error(s): {}",
            errors.len(),
            errors.join("; ")
        )));
    }
    if target.is_metadata() {
        return Err(Error::msg(format!(
            "mod {} is not loaded into memory; load it before building a recipe into it",
            target.id
        )));
    }
    let snapshot_items = target.items.clone();
    let snapshot_localizations = target.localizations.clone();
    let snapshot_carried = target.carried.clone();
    for row in &plan.rows {
        target.items.push(row.item.clone());
    }
    for (lang, key, text) in &plan.localization {
        target
            .localizations
            .entry(*lang)
            .or_default()
            .insert(key.clone(), text.clone());
    }
    // Provenance rides as a root loose file, appended to
    // any earlier recipe provenance the mod carries.
    const PROVENANCE_FILE: &str = "blacksmith-recipe-provenance.txt";
    match target
        .carried
        .iter_mut()
        .find(|entry| entry.dest == PROVENANCE_FILE)
    {
        Some(entry) => {
            let mut text = String::from_utf8_lossy(&entry.data).into_owned();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&plan.provenance);
            entry.data = text.into_bytes().into();
        }
        None => target.carried.push(CarriedEntry::new(
            PROVENANCE_FILE.to_owned(),
            None,
            plan.provenance.clone().into_bytes(),
        )),
    }
    let problems = validate_bundle(target, plan);
    if !problems.is_empty() {
        target.items = snapshot_items;
        target.localizations = snapshot_localizations;
        target.carried = snapshot_carried;
        return Err(Error::msg(format!(
            "generated recipe bundle failed its self-check (mod restored): {}",
            problems.join("; ")
        )));
    }
    Ok(AppliedRecipe {
        recipe_id: plan.recipe_id.clone(),
        rows_added: plan.rows.len(),
        localization_added: plan.localization.len(),
    })
}

// ── Editable bundle text (the builder's Text view) ───────

/// The generated bundle as editable XML text: one row
/// element per planned row (sibling-row fragment, the
/// merge manual editor's shape), each preceded by a
/// comment naming its class and destination file.
/// Localisation rows are not row XML — they stay
/// generated from the form; the trailing comment names
/// their keys, and editing the recipe row's
/// `UIName`/`UIDesc` in the text renames them (see
/// [`plan_from_bundle_text`]).
#[must_use]
pub fn bundle_text(plan: &RecipePlan) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for row in &plan.rows {
        let _ = writeln!(
            out,
            "<!-- {} -> Data/{} -->",
            row.item.entry.class, row.inner_path
        );
        out.push_str(&crate::services::item_to_xml_text(&row.item));
    }
    let recipe = plan
        .rows
        .iter()
        .find(|row| row.item.entry.class == "BlacksmithRecipe");
    if let Some(recipe) = recipe {
        let name_key = recipe.item.attr_string("UIName").unwrap_or_default();
        let desc_key = recipe.item.attr_string("UIDesc").unwrap_or_default();
        let _ = writeln!(
            out,
            "<!-- Localisation rows come from the form: {name_key} / {desc_key} \
             (editing UIName/UIDesc above renames them) -->"
        );
    }
    out
}

/// Rebuild a plan from edited bundle text (the Text
/// view). Validation is the merge manual editor's:
/// sibling-row fragment parsing with line/column parse
/// errors, then per-row parsing through
/// `items_from_xml_text` (tag/id rules, lossy-shape
/// warnings). The row set is fixed — exactly the planned
/// classes, once each; adding/removing rows is a named
/// error, contents are fully editable. Cross-references
/// must stay coherent (sketch → recipe, perk rows →
/// perk/recipe, recipe `PerkId` when present), and
/// `UIName`/`UIDesc` must stay non-empty and distinct;
/// incoherent text is `Err` (the editor keeps it intact
/// and blocks switching/building). Everything else —
/// id shapes, ingredient/product references against
/// `known_items`, collisions with `target`/the loaded
/// pool, localisation-key collisions — is recomputed as
/// plan issues, so text edits can fix form errors and
/// the generated bundle reflects the text as written.
/// Localisation texts still come from the form spec;
/// only their keys follow `UIName`/`UIDesc`.
pub fn plan_from_bundle_text(
    plan: &RecipePlan,
    text: &str,
    target: &ModData,
    known_items: Option<&[&ModItem]>,
) -> std::result::Result<RecipePlan, String> {
    let elements = crate::xml::parse_fragment(text).map_err(|e| e.to_string())?;
    // Match elements to planned rows by row tag.
    let mut rows: Vec<PlannedRow> = Vec::with_capacity(plan.rows.len());
    let mut used = vec![false; elements.len()];
    for planned in &plan.rows {
        let tag = planned.item.entry.xml_obj_name;
        let matches: Vec<usize> = elements
            .iter()
            .enumerate()
            .filter(|(_, element)| element.tag == tag)
            .map(|(index, _)| index)
            .collect();
        match matches.as_slice() {
            [] => {
                return Err(format!(
                    "missing <{tag}> row ({}): the bundle row set is fixed, edit row contents instead of removing rows",
                    planned.item.entry.class
                ));
            }
            [index] => {
                used[*index] = true;
                let rendered = elements[*index].render(0);
                let parsed = crate::services::items_from_xml_text(&rendered, &planned.item)
                    .map_err(|e| format!("<{tag}> row: {e}"))?;
                let item = parsed
                    .items
                    .into_iter()
                    .next()
                    .expect("one row element parses to one row");
                rows.push(PlannedRow {
                    item,
                    inner_path: planned.inner_path.clone(),
                });
            }
            many => {
                return Err(format!(
                    "{} <{tag}> rows: the bundle holds exactly one {} row",
                    many.len(),
                    planned.item.entry.class
                ));
            }
        }
    }
    if let Some((_, element)) = elements.iter().enumerate().find(|(index, _)| !used[*index]) {
        return Err(format!(
            "unexpected <{}> row: the bundle row set is fixed ({}), edit row contents instead of adding rows",
            element.tag,
            plan.rows
                .iter()
                .map(|row| row.item.entry.xml_obj_name)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let row_of = |class: &str| rows.iter().find(|row| row.item.entry.class == class);
    let recipe = row_of("BlacksmithRecipe").expect("planned bundle has a recipe row");
    let document = row_of("Document").expect("planned bundle has a sketch row");
    let perk = row_of("Perk").expect("planned bundle has a perk row");
    let recipe_id = recipe.item.id.clone();
    let document_id = document.item.id.clone();
    let perk_id = perk.item.id.clone();
    // Cross-reference coherence: a bundle whose rows
    // point elsewhere is not this recipe.
    let check_ref = |what: &str,
                     actual: Option<String>,
                     want: &str|
     -> std::result::Result<(), String> {
        match actual {
            Some(actual) if actual == want => Ok(()),
            Some(actual) => Err(format!(
                "{what} is '{actual}', expected '{want}': bundle cross-references must stay coherent"
            )),
            None => Err(format!(
                "{what} is missing, expected '{want}': bundle cross-references must stay coherent"
            )),
        }
    };
    check_ref(
        "Document.BlacksmithRecipeId",
        document.item.attr_string("BlacksmithRecipeId"),
        &recipe_id,
    )?;
    if let Some(perk_ref) = [
        "PerkId",
        "perk_id",
        "Perk",
        "TeachingPerkId",
        "RequiredPerkId",
    ]
    .iter()
    .find_map(|name| recipe.item.attr_string(name))
    {
        check_ref("BlacksmithRecipe perk reference", Some(perk_ref), &perk_id)?;
    }
    if let Some(script) = row_of("PerkScript") {
        check_ref(
            "perk_script.perk_id",
            script.item.attr_string("perk_id"),
            &perk_id,
        )?;
    }
    if let Some(link) = row_of("PerkRecipe") {
        check_ref(
            "perk_recipe.perk_id",
            link.item.attr_string("perk_id"),
            &perk_id,
        )?;
        check_ref(
            "perk_recipe.recipe_id",
            link.item.attr_string("recipe_id"),
            &recipe_id,
        )?;
    }
    let name_key = recipe.item.attr_string("UIName").unwrap_or_default();
    let desc_key = recipe.item.attr_string("UIDesc").unwrap_or_default();
    if name_key.trim().is_empty() || desc_key.trim().is_empty() {
        return Err(
            "BlacksmithRecipe UIName/UIDesc must stay non-empty: they name the localisation rows"
                .into(),
        );
    }
    if name_key == desc_key {
        return Err(format!(
            "BlacksmithRecipe UIName and UIDesc are both '{name_key}': name and description need distinct localisation keys"
        ));
    }
    // Localisation keys follow UIName/UIDesc; texts stay
    // the form's. Old keys come from the input plan's
    // recipe row, so repeated text edits keep renaming.
    let old_recipe = plan
        .rows
        .iter()
        .find(|row| row.item.entry.class == "BlacksmithRecipe");
    let old_name_key = old_recipe
        .and_then(|row| row.item.attr_string("UIName"))
        .unwrap_or_else(|| plan.spec.name_key());
    let old_desc_key = old_recipe
        .and_then(|row| row.item.attr_string("UIDesc"))
        .unwrap_or_else(|| plan.spec.desc_key());
    let localization: Vec<(Language, String, String)> = plan
        .localization
        .iter()
        .map(|(lang, key, text)| {
            let key = if *key == old_name_key {
                name_key.clone()
            } else if *key == old_desc_key {
                desc_key.clone()
            } else {
                key.clone()
            };
            (*lang, key, text.clone())
        })
        .collect();

    // Ingredients/products read back from the recipe
    // row's children (same aliases as template cloning).
    let mut ingredients: Vec<Ingredient> = Vec::new();
    let mut products: Vec<Product> = Vec::new();
    let mut issues: Vec<RecipeIssue> = Vec::new();
    // Comments are annotations in bundle text (the seed
    // itself carries header comments) and never ship;
    // other lossy shapes still warn.
    for warning in crate::xml::text_edit_warnings(text)
        .into_iter()
        .filter(|warning| !warning.to_lowercase().contains("comment"))
    {
        issues.push(RecipeIssue::warning(warning));
    }
    // Keep the form plan's warnings that text cannot
    // change; its errors are recomputed below.
    for issue in &plan.issues {
        if issue.severity == IssueSeverity::Warning
            && !issue.message.contains("unverified")
            && !issue.message.contains("child elements")
        {
            issues.push(issue.clone());
        }
    }
    for child in child_nodes(&recipe.item) {
        let Some(item_attr) = child_item_attr(&child) else {
            continue;
        };
        let item = child.attr(&item_attr).unwrap_or_default().to_owned();
        if is_ingredient_child(&child.tag) {
            let amount_text =
                child_amount_attr(&child).and_then(|name| child.attr(&name).map(str::to_owned));
            let amount = match amount_text.as_deref() {
                None => NonZeroU32::MIN,
                Some(raw) => {
                    if let Some(amount) = raw.trim().parse::<u32>().ok().and_then(NonZeroU32::new) {
                        amount
                    } else {
                        issues.push(RecipeIssue::error(format!(
                            "ingredient '{item}' amount '{raw}' is not a whole number >= 1"
                        )));
                        NonZeroU32::MIN
                    }
                }
            };
            ingredients.push(Ingredient { item, amount });
        } else if is_product_child(&child.tag) {
            let threshold_text =
                child_threshold_attr(&child).and_then(|name| child.attr(&name).map(str::to_owned));
            let threshold = match threshold_text.as_deref() {
                None => 0,
                Some(raw) => match raw.trim().parse::<u32>() {
                    Ok(value) if value <= 100 => value,
                    _ => {
                        issues.push(RecipeIssue::error(format!(
                            "product '{item}' threshold '{raw}' is outside 0..=100"
                        )));
                        0
                    }
                },
            };
            if let Ok(product) = Product::new(item, threshold) {
                products.push(product);
            }
        }
    }

    // Recomputed validation (mirrors plan_recipe).
    if plan.spec.name.trim().is_empty() {
        issues.push(RecipeIssue::error("recipe name is empty".into()));
    }
    if recipe_id.is_empty()
        || !recipe_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        issues.push(RecipeIssue::error(format!(
            "recipe id '{recipe_id}' may only contain letters, digits, '_', '-' and '.'"
        )));
    }
    if !is_uuid(&document_id) {
        issues.push(RecipeIssue::error(format!(
            "document_id '{document_id}' is not a GUID"
        )));
    }
    if !is_uuid(&perk_id) {
        issues.push(RecipeIssue::error(format!(
            "perk_id '{perk_id}' is not a GUID"
        )));
    }
    if ingredients.is_empty() {
        issues.push(RecipeIssue::error(
            "recipe has no ingredients; add at least one".into(),
        ));
    }
    if products.is_empty() {
        issues.push(RecipeIssue::error(
            "recipe has no products; add at least one".into(),
        ));
    }
    for (label, ids) in [
        (
            "ingredient",
            ingredients
                .iter()
                .map(|i| i.item.trim())
                .collect::<Vec<_>>(),
        ),
        (
            "product",
            products.iter().map(|p| p.item.trim()).collect::<Vec<_>>(),
        ),
    ] {
        for (index, id) in ids.iter().enumerate() {
            if id.is_empty() {
                issues.push(RecipeIssue::error(format!(
                    "{label} {} has no item id",
                    index + 1
                )));
            } else if ids[..index].contains(id) {
                issues.push(RecipeIssue::error(format!(
                    "{label} '{id}' is listed twice; merge the amounts"
                )));
            }
        }
    }
    let known: &[&ModItem] = known_items.unwrap_or(&[]);
    if known.is_empty() {
        issues.push(RecipeIssue::warning(
            "ingredient/product references are unverified: no item pool is loaded (load base-game data to check them)".into(),
        ));
    } else {
        for (label, id) in ingredients
            .iter()
            .map(|i| ("ingredient", i.item.trim()))
            .chain(products.iter().map(|p| ("product", p.item.trim())))
        {
            if !id.is_empty() && !known.iter().any(|item| item.id == id) {
                issues.push(RecipeIssue::error(format!(
                    "{label} item '{id}' is not in the loaded item pool"
                )));
            }
        }
    }
    for row in &rows {
        if target
            .items
            .iter()
            .any(|item| item.entry.class == row.item.entry.class && item.id == row.item.id)
        {
            issues.push(RecipeIssue::error(format!(
                "target mod {} already has a {} row '{}'; pick another id/name",
                target.id, row.item.entry.class, row.item.id
            )));
        }
    }
    for (class, id) in [
        ("BlacksmithRecipe", &recipe_id),
        ("Document", &document_id),
        ("Perk", &perk_id),
    ] {
        if known
            .iter()
            .any(|item| item.entry.class == class && &item.id == id)
        {
            issues.push(RecipeIssue::error(format!(
                "{class} id '{id}' already exists in the loaded pool; pick another id/name"
            )));
        }
    }
    for (lang, key, text) in &localization {
        if let Some(existing) = target.localizations.get(lang).and_then(|map| map.get(key)) {
            if existing == text {
                issues.push(RecipeIssue::warning(format!(
                    "target mod already defines {key} ({}) with the same text",
                    lang.name()
                )));
            } else {
                issues.push(RecipeIssue::error(format!(
                    "target mod already defines {key} ({}) as {existing:?}; rename the recipe or remove that row",
                    lang.name()
                )));
            }
        }
    }

    let mut spec = plan.spec.clone();
    spec.recipe_id.clone_from(&recipe_id);
    spec.document_id.clone_from(&document_id);
    spec.perk_id.clone_from(&perk_id);
    spec.ingredients = ingredients;
    spec.products = products;
    if let Some(category) = ["Category", "category"]
        .iter()
        .find_map(|name| recipe.item.attr_string(name))
        .and_then(|value| RecipeCategory::parse(&value))
    {
        spec.category = category;
    }
    if let Some(workpiece) = ["Workpiece", "workpiece", "WorkPiece"]
        .iter()
        .find_map(|name| recipe.item.attr_string(name))
    {
        spec.workpiece = Workpiece::parse(&workpiece);
    }
    if let Some(skill) = ["MinSkill", "min_skill", "MinCraftsmanship", "Skill"]
        .iter()
        .find_map(|name| recipe.item.attr_string(name))
        .and_then(|value| value.trim().parse::<u32>().ok())
    {
        spec.min_skill = skill;
    }
    let provenance = {
        use std::fmt::Write as _;
        let mut out = String::new();
        let _ = writeln!(
            out,
            "Blacksmith recipe {recipe_id} ({:?}) generated by ModForge recipe builder, edited in its text view",
            spec.name.trim()
        );
        let _ = writeln!(out, "Sketch Document: {document_id}");
        let _ = writeln!(out, "Teaching perk: {perk_id}");
        for row in &rows {
            let _ = writeln!(
                out,
                "Row {} {} -> Data/{}",
                row.item.entry.class, row.item.id, row.inner_path
            );
        }
        for (lang, key, _) in &localization {
            let _ = writeln!(out, "Localisation {} {key}", lang.name());
        }
        out
    };
    Ok(RecipePlan {
        spec,
        recipe_id,
        document_id,
        perk_id,
        rows,
        localization,
        issues,
        provenance,
    })
}

// ── Headless folder apply ─────────────────────────────────

/// Outcome of [`apply_to_folder`].
#[derive(Debug)]
pub struct FolderApply {
    pub plan: RecipePlan,
    /// `None` on a dry run.
    pub applied: Option<AppliedRecipe>,
    /// Folder backup taken before export (`None` on dry
    /// run, or when the folder held no files to back up).
    pub backup_dir: Option<PathBuf>,
    /// Folder-checker summary after export (`None` on dry
    /// run).
    pub check_summary: Option<String>,
}

fn copy_tree_files(src: &Path, dest: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    crate::pak::collect_files(src, &mut files);
    let mut copied = Vec::new();
    for file in files {
        let rel = file.strip_prefix(src).unwrap_or(&file).to_path_buf();
        if crate::paths::is_stage_rel(&rel.to_string_lossy().replace('\\', "/")) {
            continue;
        }
        let target = dest.join(&rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(&file, &target)?;
        copied.push(rel);
    }
    Ok(copied)
}

/// Restore `folder` from a [`copy_tree_files`] backup:
/// files the export created are removed, backed-up files
/// copied back. Only paths inside the two trees are
/// touched; `_stage` is export scratch and left alone.
fn restore_tree(folder: &Path, backup: &Path, backed_up: &[PathBuf]) -> Result<()> {
    let mut current = Vec::new();
    crate::pak::collect_files(folder, &mut current);
    for file in current {
        let rel = file.strip_prefix(folder).unwrap_or(&file).to_path_buf();
        if crate::paths::is_stage_rel(&rel.to_string_lossy().replace('\\', "/")) {
            continue;
        }
        if !backed_up.contains(&rel) {
            std::fs::remove_file(&file)?;
        }
    }
    for rel in backed_up {
        let target = folder.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(backup.join(rel), &target)?;
    }
    Ok(())
}

/// Headless build into a mod folder: full-load, plan,
/// (dry run stops here), back the folder up under
/// `config_dir/Backups/blacksmith-recipe/<modid>/<stamp>/`,
/// apply in memory, export back into the same folder
/// through the normal pipeline (patch tables
/// `__<modid>`, localisation paks, provenance file), then
/// run the folder checker; checker errors roll the folder
/// back from the backup and are returned as the error.
/// `known_items`/`template` come from the caller's loaded
/// pool when it has one (the CLI passes `None`).
pub fn apply_to_folder(
    folder: &Path,
    spec: &RecipeSpec,
    known_items: Option<&[&ModItem]>,
    template: Option<&RecipeTemplate>,
    config_dir: &Path,
    dry_run: bool,
) -> Result<FolderApply> {
    if !folder.is_dir() {
        return Err(Error::msg(format!(
            "mod folder {} does not exist",
            folder.display()
        )));
    }
    let mut mod_data = crate::services::load_mod_with_icon_loading(
        folder,
        crate::services::IconLoading::FallbackOnly,
    );
    if mod_data.skipped_pak_entries > 0 {
        return Err(Error::msg(format!(
            "mod {} load skipped {} unreadable pak entr{}; refusing to build into an incomplete load",
            mod_data.id,
            mod_data.skipped_pak_entries,
            if mod_data.skipped_pak_entries == 1 {
                "y"
            } else {
                "ies"
            }
        )));
    }
    let plan = plan_recipe(spec, &mod_data, known_items, template);
    if dry_run {
        return Ok(FolderApply {
            plan,
            applied: None,
            backup_dir: None,
            check_summary: None,
        });
    }
    if plan.has_errors() {
        let errors: Vec<&str> = plan.errors().map(|e| e.message.as_str()).collect();
        return Err(Error::msg(format!(
            "recipe plan has {} error(s): {}",
            errors.len(),
            errors.join("; ")
        )));
    }
    let stamp = crate::util::timestamp(crate::util::TimestampPrecision::Millis);
    let backup_dir = config_dir
        .join("Backups")
        .join("blacksmith-recipe")
        .join(&mod_data.id)
        .join(stamp);
    let backed_up = copy_tree_files(folder, &backup_dir)?;
    let backup_dir = if backed_up.is_empty() {
        None
    } else {
        Some(backup_dir)
    };
    let rollback = |folder: &Path, backup: &Option<PathBuf>| {
        if let Some(backup) = backup {
            let _ = restore_tree(folder, backup, &backed_up);
        }
    };
    let applied = match apply_plan(&mut mod_data, &plan) {
        Ok(applied) => applied,
        Err(e) => {
            rollback(folder, &backup_dir);
            return Err(e);
        }
    };
    mod_data.target_folder = Some(folder.to_path_buf());
    if let Err(e) = crate::services::export_mod_with_options(
        &mod_data,
        "",
        config_dir,
        crate::services::ExportOptions::default(),
    ) {
        rollback(folder, &backup_dir);
        return Err(Error::msg(format!(
            "recipe export failed (folder rolled back): {e}"
        )));
    }
    let report = match crate::validate::validate_mod_folder(folder) {
        Ok(report) => report,
        Err(e) => {
            rollback(folder, &backup_dir);
            return Err(Error::msg(format!(
                "post-build folder check could not run (folder rolled back): {e}"
            )));
        }
    };
    let (errors, warnings, infos) = report.counts();
    if errors > 0 {
        let named: Vec<String> = report
            .findings
            .iter()
            .filter(|f| f.severity() == crate::validate::Severity::Error)
            .take(10)
            .map(|f| format!("{} — {}", f.location(), f.message()))
            .collect();
        rollback(folder, &backup_dir);
        return Err(Error::msg(format!(
            "generated bundle failed the folder check with {errors} error(s) (folder rolled back): {}",
            named.join("; ")
        )));
    }
    Ok(FolderApply {
        plan,
        applied: Some(applied),
        backup_dir,
        check_summary: Some(format!(
            "{errors} error(s), {warnings} warning(s), {infos} info"
        )),
    })
}

#[cfg(test)]
#[path = "blacksmith_recipe_tests.rs"]
mod tests;
