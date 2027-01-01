//! Tests for `blacksmith_recipe`.

use super::*;

const IRON: &str = "92aa6120-028e-48ee-8ed1-1c5f91afaa26";
const SWORD: &str = "efa237c7-3905-4813-b9c3-a32b449c17ad";

fn spec() -> RecipeSpec {
    RecipeSpec {
        name: "Guild Sword".into(),
        description: "The sword every guild member forges once.".into(),
        category: RecipeCategory::ShortSword,
        workpiece: Workpiece::Sword,
        min_skill: 3,
        ingredients: vec![Ingredient {
            item: IRON.into(),
            amount: NonZeroU32::new(2).unwrap(),
        }],
        products: vec![Product::new(SWORD, 40).unwrap()],
        document_id: "11111111-2222-4333-8444-555555555555".into(),
        perk_id: "66666666-7777-4888-8999-000000000000".into(),
        ..RecipeSpec::default()
    }
}

fn target() -> ModData {
    ModData::new("my_mod", "My Mod", "", "me", "1.0", "2026-01-01")
}

fn known_pool() -> Vec<ModItem> {
    let misc = entry("MiscItem");
    vec![
        ModItem::new(misc, IRON, "Tables.pak:Libs/Tables/item/item.xml"),
        ModItem::new(
            entry("MeleeWeapon"),
            SWORD,
            "Tables.pak:Libs/Tables/item/item.xml",
        ),
    ]
}

#[test]
fn slug_and_derived_ids() {
    assert_eq!(slugify("Knight's Sword!"), "knight_s_sword");
    assert_eq!(slugify("  --  "), "");
    let spec = spec();
    assert_eq!(spec.resolved_recipe_id(), "r_guild_sword");
    assert_eq!(spec.name_key(), "ui_nm_recipe_guild_sword");
    assert_eq!(spec.desc_key(), "ui_in_recipe_guild_sword");
}

#[test]
fn json_spec_round_trips_and_names_unknown_keys() {
    let text = r#"{
        "name": "Guild Sword",
        "description": "Forge it.",
        "category": "ShortSword",
        "workpiece": "sword",
        "min_skill": 3,
        "ingredients": [{"item": "iron-id", "amount": 2}],
        "products": ["sword-id", {"item": "better-id", "threshold": 80}],
        "localization_scope": "all",
        "localization": {"German": {"name": "Gildenschwert"}},
        "extra_attrs": {"recipe": {"CustomFlag": "1"}}
    }"#;
    let spec = RecipeSpec::from_json(text).unwrap();
    assert_eq!(spec.ingredients[0].amount.get(), 2);
    assert_eq!(spec.products[0].threshold, 0);
    assert_eq!(spec.products[1].threshold, 80);
    assert_eq!(spec.localization_scope, LocalizationScope::All);
    let again = RecipeSpec::from_json(&spec.to_json()).unwrap();
    assert_eq!(again.name, spec.name);
    assert_eq!(again.ingredients, spec.ingredients);
    assert_eq!(again.products, spec.products);
    assert_eq!(again.extra_attrs, spec.extra_attrs);

    let err = RecipeSpec::from_json(r#"{"name": "x", "ingredints": []}"#).unwrap_err();
    assert!(err.contains("ingredints"), "{err}");
    let err =
        RecipeSpec::from_json(r#"{"name": "x", "ingredients": [{"item": "a", "amount": 0}]}"#)
            .unwrap_err();
    assert!(err.contains("at least 1"), "{err}");
    let err =
        RecipeSpec::from_json(r#"{"name": "x", "products": [{"item": "a", "threshold": 101}]}"#)
            .unwrap_err();
    assert!(err.contains("threshold"), "{err}");
}

#[test]
fn plan_generates_whole_bundle_with_patch_paths() {
    let plan = plan_recipe(
        &spec(),
        &target(),
        Some(&known_pool().iter().collect::<Vec<_>>()),
        None,
    );
    assert!(!plan.has_errors(), "{:?}", plan.issues);
    let classes: Vec<&str> = plan.rows.iter().map(|r| r.item.entry.class).collect();
    assert_eq!(
        classes,
        ["BlacksmithRecipe", "Document", "Perk", "PerkScript"]
    );
    assert_eq!(
        plan.rows[0].inner_path,
        "Libs/Tables/minigame/BlacksmithRecipes__my_mod.xml"
    );
    assert_eq!(plan.rows[1].inner_path, "Libs/Tables/item/item__my_mod.xml");
    assert_eq!(plan.rows[2].inner_path, "Libs/Tables/rpg/perk__my_mod.xml");
    assert_eq!(
        plan.rows[3].inner_path,
        "Libs/Tables/rpg/perk_script__my_mod.xml"
    );
    let recipe = &plan.rows[0].item;
    assert_eq!(
        recipe.attr_string("UIName").as_deref(),
        Some("ui_nm_recipe_guild_sword")
    );
    assert_eq!(
        recipe.attr_string("PerkId").as_deref(),
        Some(plan.perk_id.as_str())
    );
    let children = child_nodes(recipe);
    assert_eq!(children.len(), 2);
    assert_eq!(children[0].tag, "Ingredient");
    assert_eq!(children[0].attr("ItemId"), Some(IRON));
    assert_eq!(children[0].attr("Amount"), Some("2"));
    assert_eq!(children[1].tag, "Product");
    assert_eq!(children[1].attr("Threshold"), Some("40"));
    let document = &plan.rows[1].item;
    assert_eq!(
        document.attr_string("BlacksmithRecipeId").as_deref(),
        Some("r_guild_sword")
    );
    // English-only by default, with the fallback warning.
    assert_eq!(plan.localization.len(), 2);
    assert!(
        plan.issues
            .iter()
            .any(|i| i.message.contains("English-only")),
        "{:?}",
        plan.issues
    );
    assert!(plan.provenance.contains("r_guild_sword"));
    assert!(plan.to_text().contains("BlacksmithRecipes__my_mod.xml"));
}

#[test]
fn plan_errors_name_collisions_and_invalid_refs() {
    let mut target = target();
    target.items.push(ModItem::new(
        entry("BlacksmithRecipe"),
        "r_guild_sword",
        "Libs/Tables/minigame/BlacksmithRecipes.xml",
    ));
    let mut bad = spec();
    bad.ingredients.push(Ingredient {
        item: "not-a-loaded-item".into(),
        amount: NonZeroU32::MIN,
    });
    bad.ingredients.push(Ingredient {
        item: IRON.into(),
        amount: NonZeroU32::MIN,
    });
    let plan = plan_recipe(
        &bad,
        &target,
        Some(&known_pool().iter().collect::<Vec<_>>()),
        None,
    );
    let errors: Vec<&str> = plan.errors().map(|e| e.message.as_str()).collect();
    assert!(
        errors
            .iter()
            .any(|e| e.contains("already has a BlacksmithRecipe")),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|e| e.contains("not-a-loaded-item")),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|e| e.contains("listed twice")),
        "{errors:?}"
    );
    // Applying an error plan refuses and changes nothing.
    let before = target.items.len();
    apply_plan(&mut target, &plan).unwrap_err();
    assert_eq!(target.items.len(), before);
}

#[test]
fn unverified_refs_warn_without_a_pool() {
    let plan = plan_recipe(&spec(), &target(), None, None);
    assert!(!plan.has_errors(), "{:?}", plan.issues);
    assert!(
        plan.issues.iter().any(|i| i.message.contains("unverified")),
        "{:?}",
        plan.issues
    );
}

#[test]
fn localization_all_scope_and_overrides() {
    let mut spec = spec();
    spec.localization_scope = LocalizationScope::All;
    spec.localization
        .insert("German".into(), ("Gildenschwert".into(), String::new()));
    let plan = plan_recipe(
        &spec,
        &target(),
        Some(&known_pool().iter().collect::<Vec<_>>()),
        None,
    );
    assert!(!plan.has_errors(), "{:?}", plan.issues);
    // Two keys in every valid language.
    assert_eq!(plan.localization.len(), Language::valid().count() * 2);
    let german_name = plan
        .localization
        .iter()
        .find(|(lang, key, _)| lang.name() == "German" && key.contains("ui_nm"))
        .map(|(_, _, text)| text.as_str());
    assert_eq!(german_name, Some("Gildenschwert"));
    // Unknown language is a named error.
    spec.localization
        .insert("Klingon".into(), ("x".into(), "y".into()));
    let plan = plan_recipe(
        &spec,
        &target(),
        Some(&known_pool().iter().collect::<Vec<_>>()),
        None,
    );
    assert!(
        plan.errors().any(|e| e.message.contains("Klingon")),
        "{:?}",
        plan.issues
    );
}

fn vanilla_pool() -> Vec<ModItem> {
    let perk_id = "aaaaaaaa-1111-4222-8333-444444444444";
    let mut recipe_attrs = vec![
        Attribute::string("Id", "r_vanilla_sword"),
        Attribute::string("UIName", "ui_nm_recipe_vanilla"),
        Attribute::string("UIDesc", "ui_in_recipe_vanilla"),
        Attribute::string("Category", "ShortSword"),
        Attribute::string("Workpiece", "sword"),
        Attribute::string("MinSkill", "5"),
        Attribute::string("PerkId", perk_id),
        Attribute::string("VanillaOnlyFlag", "keep-me"),
    ];
    let mut ingredient = XmlNode::new("Ingredient");
    ingredient.set_attr("Name", IRON);
    ingredient.set_attr("Amount", "3");
    let mut product = XmlNode::new("Product");
    product.set_attr("Name", SWORD);
    product.set_attr("Threshold", "10");
    let mut note = XmlNode::new("Note");
    note.text = "vanilla note".into();
    recipe_attrs.push(Attribute {
        name: crate::model::intern("Ingredient"),
        value: AttrValue::XmlNode(ingredient),
    });
    recipe_attrs.push(Attribute {
        name: crate::model::intern("Product"),
        value: AttrValue::XmlNode(product),
    });
    recipe_attrs.push(Attribute {
        name: crate::model::intern("Note"),
        value: AttrValue::XmlNode(note),
    });
    vec![
        ModItem::with_attributes(
            entry("BlacksmithRecipe"),
            "r_vanilla_sword",
            "Tables.pak:Libs/Tables/minigame/BlacksmithRecipes.xml",
            recipe_attrs,
        ),
        ModItem::with_attributes(
            entry("Document"),
            "bbbbbbbb-1111-4222-8333-444444444444",
            "Tables.pak:Libs/Tables/item/item.xml",
            vec![
                Attribute::string("Id", "bbbbbbbb-1111-4222-8333-444444444444"),
                Attribute::string("Name", "sketch_vanilla"),
                Attribute::string("BlacksmithRecipeId", "r_vanilla_sword"),
                Attribute::string("Price", "250"),
            ],
        ),
        ModItem::with_attributes(
            entry("Perk"),
            perk_id,
            "Tables.pak:Libs/Tables/rpg/perk.xml",
            vec![
                Attribute::string("perk_id", perk_id),
                Attribute::string("perk_name", "Vanilla recipe perk"),
                Attribute::string("visibility", "0"),
                Attribute::string("autolearnable", "false"),
                Attribute::string("stat_selector", "craftsmanship"),
            ],
        ),
        ModItem::with_attributes(
            entry("PerkScript"),
            format!("{perk_id}+vanilla_sword"),
            "Tables.pak:Libs/Tables/rpg/perk_script.xml",
            vec![
                Attribute::string("perk_id", perk_id),
                Attribute::string("perk_editor_name", "vanilla_sword"),
                Attribute::string("script_name", "recipe_unlock"),
            ],
        ),
        ModItem::with_attributes(
            entry("PerkRecipe"),
            format!("{perk_id}+r_vanilla_sword"),
            "Tables.pak:Libs/Tables/rpg/perk_recipe.xml",
            vec![
                Attribute::string("perk_id", perk_id),
                Attribute::string("recipe_id", "r_vanilla_sword"),
            ],
        ),
    ]
}

#[test]
fn template_clones_vanilla_shapes_and_substitutes_ids() {
    let pool = vanilla_pool();
    let choices = template_choices(&pool);
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0].recipe_id, "r_vanilla_sword");
    let template = template_from_pool(&pool, "r_vanilla_sword").unwrap();
    assert!(template.document.is_some());
    assert!(template.perk.is_some());
    assert!(template.perk_script.is_some());
    assert!(template.perk_recipe.is_some());

    // Clone-start spec reads the template back.
    let cloned = spec_from_template(&template);
    assert_eq!(cloned.category, RecipeCategory::ShortSword);
    assert_eq!(cloned.min_skill, 5);
    assert_eq!(cloned.ingredients.len(), 1);
    assert_eq!(cloned.ingredients[0].amount.get(), 3);
    assert_eq!(cloned.products[0].threshold, 10);

    let plan = plan_recipe(
        &spec(),
        &target(),
        Some(&known_pool().iter().collect::<Vec<_>>()),
        Some(&template),
    );
    assert!(!plan.has_errors(), "{:?}", plan.issues);
    // perk_recipe rides along only because the template has one.
    assert_eq!(plan.rows.len(), 5);
    let recipe = &plan.rows[0].item;
    assert_eq!(
        recipe.attr_string("VanillaOnlyFlag").as_deref(),
        Some("keep-me"),
        "unknown template attributes preserved"
    );
    let children = child_nodes(recipe);
    // Template child shape (Name=, not ItemId=) is kept,
    // amounts come from the spec, the Note child survives.
    assert_eq!(children[0].attr("Name"), Some(IRON));
    assert_eq!(children[0].attr("Amount"), Some("2"));
    assert!(children.iter().any(|c| c.tag == "Note"));
    let document = &plan.rows[1].item;
    assert_eq!(document.attr_string("Price").as_deref(), Some("250"));
    assert_eq!(document.id, plan.document_id);
    let perk_script = &plan.rows[3].item;
    assert_eq!(
        perk_script.attr_string("script_name").as_deref(),
        Some("recipe_unlock")
    );
    assert_eq!(
        perk_script.attr_string("perk_id").as_deref(),
        Some(plan.perk_id.as_str())
    );
    let perk_recipe = &plan.rows[4].item;
    assert_eq!(
        perk_recipe.attr_string("recipe_id").as_deref(),
        Some("r_guild_sword")
    );
}

#[test]
fn apply_plan_adds_bundle_and_provenance() {
    let mut target = target();
    let plan = plan_recipe(
        &spec(),
        &target,
        Some(&known_pool().iter().collect::<Vec<_>>()),
        None,
    );
    let applied = apply_plan(&mut target, &plan).unwrap();
    assert_eq!(applied.rows_added, 4);
    assert_eq!(target.items.len(), 4);
    assert!(validate_bundle(&target, &plan).is_empty());
    let english = &target.localizations[&Language::ENGLISH];
    assert_eq!(english["ui_nm_recipe_guild_sword"], "Guild Sword");
    assert!(target
        .carried
        .iter()
        .any(|e| e.dest == "blacksmith-recipe-provenance.txt"));
    // Building the same recipe again now collides by name.
    let plan2 = plan_recipe(
        &spec(),
        &target,
        Some(&known_pool().iter().collect::<Vec<_>>()),
        None,
    );
    assert!(plan2.has_errors(), "{:?}", plan2.issues);
}

#[test]
fn apply_plan_refuses_metadata_mod() {
    let mut target = target();
    target.load_level = crate::model::ModLoadLevel::Metadata;
    let plan = plan_recipe(
        &spec(),
        &target,
        Some(&known_pool().iter().collect::<Vec<_>>()),
        None,
    );
    let err = apply_plan(&mut target, &plan).unwrap_err();
    assert!(err.to_string().contains("not loaded"), "{err}");
    assert!(target.items.is_empty());
}

#[test]
fn extra_attrs_win_but_cannot_override_identity() {
    let mut spec = spec();
    spec.extra_attrs
        .recipe
        .insert("CustomFlag".into(), "1".into());
    spec.extra_attrs
        .document
        .insert("Price".into(), "500".into());
    let plan = plan_recipe(
        &spec,
        &target(),
        Some(&known_pool().iter().collect::<Vec<_>>()),
        None,
    );
    assert!(!plan.has_errors(), "{:?}", plan.issues);
    assert_eq!(
        plan.rows[0].item.attr_string("CustomFlag").as_deref(),
        Some("1")
    );
    assert_eq!(
        plan.rows[1].item.attr_string("Price").as_deref(),
        Some("500")
    );

    spec.extra_attrs
        .recipe
        .insert("Id".into(), "r_other".into());
    let plan = plan_recipe(
        &spec,
        &target(),
        Some(&known_pool().iter().collect::<Vec<_>>()),
        None,
    );
    assert!(
        plan.errors().any(|e| e.message.contains("extra_attrs")),
        "{:?}",
        plan.issues
    );
}

#[test]
fn folder_apply_dry_run_writes_nothing_then_apply_exports_and_checks() {
    let root = crate::util::temp_dir("blacksmith-recipe");
    let folder = root.join("my_mod");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("mod.manifest"),
        r#"<?xml version="1.0" encoding="us-ascii"?>
<kcd_mod>
  <info>
    <name>My Mod</name>
    <modid>my_mod</modid>
    <description></description>
    <author>me</author>
    <version>1.0</version>
    <created_on>2026-01-01</created_on>
  </info>
</kcd_mod>
"#,
    )
    .unwrap();
    let config = root.join("config");
    let dry = apply_to_folder(&folder, &spec(), None, None, &config, true).unwrap();
    assert!(dry.applied.is_none());
    assert!(!folder.join("Data").exists(), "dry run wrote Data/");
    assert!(!config.exists(), "dry run wrote a backup");

    let done = apply_to_folder(&folder, &spec(), None, None, &config, false).unwrap();
    assert!(done.applied.is_some());
    assert!(done.backup_dir.is_some(), "backup taken");
    assert!(
        done.check_summary
            .as_deref()
            .is_some_and(|s| s.starts_with("0 error")),
        "{:?}",
        done.check_summary
    );
    // The exported mod reloads with the whole bundle.
    let reloaded = crate::services::load_mod(&folder);
    for class in ["BlacksmithRecipe", "Document", "Perk", "PerkScript"] {
        assert!(
            reloaded.items.iter().any(|i| i.entry.class == class),
            "{class} missing after export: {:?}",
            reloaded
                .items
                .iter()
                .map(|i| (i.entry.class, i.id.as_str()))
                .collect::<Vec<_>>()
        );
    }
    let english = &reloaded.localizations[&Language::ENGLISH];
    assert_eq!(english["ui_nm_recipe_guild_sword"], "Guild Sword");
    assert!(folder.join("blacksmith-recipe-provenance.txt").is_file());
    // And the folder checker agrees the bundle is clean.
    let report = crate::validate::validate_mod_folder(&folder).unwrap();
    assert_eq!(report.counts().0, 0, "{}", report.to_text());
}

#[test]
fn mod_pool_templates_and_refs_validate_like_vanilla() {
    // A loaded mod's pool: its own recipe (same id shape
    // as a vanilla one could have) plus a mod-only item
    // used as the ingredient.
    let mod_item = "12345678-1234-4234-8234-123456789abc";
    let mut mod_pool = vanilla_pool();
    mod_pool.push(ModItem::new(
        entry("MiscItem"),
        mod_item,
        "cool_mod.pak:Libs/Tables/item/item.xml",
    ));
    mod_pool.push(ModItem::new(
        entry("MeleeWeapon"),
        SWORD,
        "cool_mod.pak:Libs/Tables/item/item.xml",
    ));
    // Template resolves from the mod pool itself.
    let template = template_from_pool(&mod_pool, "r_vanilla_sword").unwrap();
    assert!(template.document.is_some());
    // Ingredient from the mod pool validates against it.
    let mut spec = spec();
    spec.ingredients[0].item = mod_item.into();
    let known: Vec<&ModItem> = mod_pool.iter().collect();
    let plan = plan_recipe(&spec, &target(), Some(&known), Some(&template));
    assert!(!plan.has_errors(), "{:?}", plan.issues);
    // The same ingredient without that pool loaded is a
    // named error, not a silent pass.
    let vanilla_known = known_pool();
    let known: Vec<&ModItem> = vanilla_known.iter().collect();
    let plan = plan_recipe(&spec, &target(), Some(&known), None);
    assert!(
        plan.errors().any(|e| e.message.contains(mod_item)),
        "{:?}",
        plan.issues
    );
    // A recipe id another loaded pool already owns
    // collides by name.
    spec.recipe_id = "r_vanilla_sword".into();
    let known: Vec<&ModItem> = mod_pool.iter().collect();
    let plan = plan_recipe(&spec, &target(), Some(&known), None);
    assert!(
        plan.errors()
            .any(|e| e.message.contains("already exists in the loaded pool")),
        "{:?}",
        plan.issues
    );
}

#[test]
fn bundle_text_round_trips_and_edits_reflect_in_plan() {
    let known_pool = known_pool();
    let known: Vec<&ModItem> = known_pool.iter().collect();
    let plan = plan_recipe(&spec(), &target(), Some(&known), None);
    let text = bundle_text(&plan);
    assert!(text.contains("BlacksmithRecipes__my_mod.xml"), "{text}");
    assert!(text.contains("ui_nm_recipe_guild_sword"), "{text}");
    // Unedited seed parses back to the same bundle.
    let again = plan_from_bundle_text(&plan, &text, &target(), Some(&known)).unwrap();
    assert!(!again.has_errors(), "{:?}", again.issues);
    assert_eq!(again.recipe_id, plan.recipe_id);
    assert_eq!(again.rows.len(), plan.rows.len());
    // Edits: amount, a custom attribute, renamed
    // localisation keys. The bundle reflects all three.
    let edited = text
        .replace("Amount=\"2\"", "Amount=\"5\"")
        .replace("MinSkill=\"3\"", "MinSkill=\"7\" CustomFlag=\"text-edit\"")
        .replace("ui_nm_recipe_guild_sword", "ui_nm_my_custom_name")
        .replace("ui_in_recipe_guild_sword", "ui_in_my_custom_desc");
    let edited_plan = plan_from_bundle_text(&plan, &edited, &target(), Some(&known)).unwrap();
    assert!(!edited_plan.has_errors(), "{:?}", edited_plan.issues);
    assert_eq!(edited_plan.spec.ingredients[0].amount.get(), 5);
    assert_eq!(edited_plan.spec.min_skill, 7);
    let recipe = &edited_plan.rows[0].item;
    assert_eq!(
        recipe.attr_string("CustomFlag").as_deref(),
        Some("text-edit")
    );
    assert!(
        edited_plan
            .localization
            .iter()
            .any(|(_, key, text)| key == "ui_nm_my_custom_name" && text == "Guild Sword"),
        "{:?}",
        edited_plan.localization
    );
    // Applying writes the edited rows + renamed keys and
    // the bundle self-check agrees.
    let mut target = target();
    apply_plan(&mut target, &edited_plan).unwrap();
    assert!(validate_bundle(&target, &edited_plan).is_empty());
    let english = &target.localizations[&Language::ENGLISH];
    assert_eq!(english["ui_nm_my_custom_name"], "Guild Sword");
    let children = child_nodes(
        target
            .items
            .iter()
            .find(|i| i.entry.class == "BlacksmithRecipe")
            .unwrap(),
    );
    assert_eq!(children[0].attr("Amount"), Some("5"));
}

#[test]
fn bundle_text_invalid_blocks_with_named_errors() {
    let known_pool = known_pool();
    let known: Vec<&ModItem> = known_pool.iter().collect();
    let plan = plan_recipe(&spec(), &target(), Some(&known), None);
    let text = bundle_text(&plan);
    // Broken XML: line/column parse error.
    let broken = text.replace("</BlacksmithRecipe>", "</BlacksmithRecip>");
    let err = plan_from_bundle_text(&plan, &broken, &target(), Some(&known)).unwrap_err();
    assert!(err.contains("line"), "{err}");
    // Missing row and extra row are named.
    let missing = text.replace("<perk ", "<perk_gone ");
    let err = plan_from_bundle_text(&plan, &missing, &target(), Some(&known)).unwrap_err();
    assert!(err.contains("missing <perk>"), "{err}");
    let extra = format!("{text}<Buff buff_id=\"x\"/>\n");
    let err = plan_from_bundle_text(&plan, &extra, &target(), Some(&known)).unwrap_err();
    assert!(err.contains("unexpected <Buff>"), "{err}");
    // Incoherent cross-reference.
    let incoherent = text.replace(
        "BlacksmithRecipeId=\"r_guild_sword\"",
        "BlacksmithRecipeId=\"r_elsewhere\"",
    );
    let err = plan_from_bundle_text(&plan, &incoherent, &target(), Some(&known)).unwrap_err();
    assert!(err.contains("BlacksmithRecipeId"), "{err}");
    // Unknown ingredient: coherent text, plan error
    // blocks the build instead.
    let unknown = text.replace(IRON, "not-a-loaded-item");
    let plan2 = plan_from_bundle_text(&plan, &unknown, &target(), Some(&known)).unwrap();
    assert!(
        plan2
            .errors()
            .any(|e| e.message.contains("not-a-loaded-item")),
        "{:?}",
        plan2.issues
    );
    let mut apply_target = target();
    apply_plan(&mut apply_target, &plan2).unwrap_err();
    assert!(apply_target.items.is_empty());
    // Text can also fix a form error: unknown ingredient
    // in the form, corrected in the text.
    let mut bad_spec = spec();
    bad_spec.ingredients[0].item = "not-a-loaded-item".into();
    let bad_plan = plan_recipe(&bad_spec, &target(), Some(&known), None);
    assert!(bad_plan.has_errors());
    let fixed = bundle_text(&bad_plan).replace("not-a-loaded-item", IRON);
    let fixed_plan = plan_from_bundle_text(&bad_plan, &fixed, &target(), Some(&known)).unwrap();
    assert!(!fixed_plan.has_errors(), "{:?}", fixed_plan.issues);
}
