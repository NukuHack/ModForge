# Roadmap

Ideas that are not implemented yet (pull requests welcome).

**Editors**
- Parse more file types: `.adb` (animation database), BehaviorTrees, `.gfx`, `.bk2`. (`.mtl` material XML and `SurfaceTypes` already parse; a full `--scan-paks` of the game data shows no text/XML/JSON format left unparsed, only binary payload.)
- Derive more editors from the game's `.xsd` schemas.
- Make the checker look at more than `Libs/Tables`.
- More item models beyond the current ones.
- Files page: for files inside paks, allow overriding base-game data with a 0-byte `.tbl`.

**Mods**

**Distribution**
- Code signing / notarisation of the Windows and macOS packages.


## Tables not yet covered (from `Tables.pak`)

These all parse as generic XML tables (items are extracted and
editable as generic rows); "not covered" means there is no dedicated
typed model/editor for them yet, unlike e.g. items, buffs or perks.

- `Libs/Tables/item/armor_archetype2body_subpart.xml`
- `Libs/Tables/item/attachment_slot.xml`
- `Libs/Tables/item/clothing_preset.xml`
- `Libs/Tables/item/EquipmentPresetFilter.xml`
- `Libs/Tables/minigame/AlchemyCrushableSpecialIngredient.xml`
- `Libs/Tables/minigame/AlchemyFeedback.xml`
- `Libs/Tables/minigame/AlchemyPotionBase.xml`
- `Libs/Tables/minigame/AlchemyRecipe.xml`
- `Libs/Tables/minigame/AlchemyRecipeStepType.xml`
- `Libs/Tables/minigame/BlacksmithTemperatures.xml`
- `Libs/Tables/minigame/BlacksmithWorkpieces.xml`
- `Libs/Tables/minigame/forge_asset.xml`
- `Libs/Tables/minigame/forge_slot.xml`
- `Libs/Tables/minigame/forge_slot_prerequisite.xml`
- `Libs/Tables/minigame/forge_wardrobe_item_filter.xml`
- `Libs/Tables/music/music_world_quantity.xml`
- `Libs/Tables/player.xml`
- `Libs/Tables/rpg/achievement.xml`
- `Libs/Tables/rpg/angriness_enum.xml`
- `Libs/Tables/rpg/angriness_flag.xml`
- `Libs/Tables/rpg/angriness_type.xml`
- `Libs/Tables/rpg/barber_option.xml`
- `Libs/Tables/rpg/buff_ai_tag.xml`
- `Libs/Tables/rpg/buff_class.xml`
- `Libs/Tables/rpg/buff_exclusivity.xml`
- `Libs/Tables/rpg/buff_family.xml`
- `Libs/Tables/rpg/buff_implementation.xml`
- `Libs/Tables/rpg/buff_lifetime.xml`
- `Libs/Tables/rpg/buff_ui_type.xml`
- `Libs/Tables/rpg/buff_ui_visibility.xml`
- `Libs/Tables/rpg/crime.xml`
- `Libs/Tables/rpg/game_over.xml`
- `Libs/Tables/rpg/game_over_type.xml`
- `Libs/Tables/rpg/gender.xml`
- `Libs/Tables/rpg/location.xml`
- `Libs/Tables/rpg/location2perk.xml`
- `Libs/Tables/rpg/location_category.xml`
- `Libs/Tables/rpg/money_change.xml`
- `Libs/Tables/rpg/morale_change.xml`
- `Libs/Tables/rpg/perk_combat_technique.xml`
- `Libs/Tables/rpg/perk_recipe.xml`
- `Libs/Tables/rpg/perk_rpg_param_override.xml`
- `Libs/Tables/rpg/perk_soul_ability.xml`
- `Libs/Tables/rpg/perk_visibility.xml`
- `Libs/Tables/rpg/poi_type.xml`
- `Libs/Tables/rpg/poi_type2perk.xml`
- `Libs/Tables/rpg/race.xml`
- `Libs/Tables/rpg/reading_spot_type.xml`
- `Libs/Tables/rpg/relationship_flag.xml`
- `Libs/Tables/rpg/reputation_change_target.xml`
- `Libs/Tables/rpg/reputation_condition.xml`
- `Libs/Tables/rpg/role.xml`
- `Libs/Tables/rpg/rpg_context_tag.xml`
- `Libs/Tables/rpg/rpg_context_type.xml`
- `Libs/Tables/rpg/rpg_damage_type.xml`
- `Libs/Tables/rpg/rpg_movement_type.xml`
- `Libs/Tables/rpg/rpg_sound.xml`
- `Libs/Tables/rpg/skill.xml`
- `Libs/Tables/rpg/skill2item_category.xml`
- `Libs/Tables/rpg/skill_category.xml`
- `Libs/Tables/rpg/skill_check_difficulty.xml`
- `Libs/Tables/rpg/skill_lesson_level.xml`
- `Libs/Tables/rpg/skill_teacher.xml`
- `Libs/Tables/rpg/skiptime_type.xml`
- `Libs/Tables/rpg/sleeping_spot_type.xml`
- `Libs/Tables/rpg/social_class.xml`
- `Libs/Tables/rpg/soul.xml`
- `Libs/Tables/rpg/soul2perk.xml`
- `Libs/Tables/rpg/soul2skald_skill.xml`
- `Libs/Tables/rpg/soul2skald_soul_stat.xml`
- `Libs/Tables/rpg/soul_ability.xml`
- `Libs/Tables/rpg/soul_archetype.xml`
- `Libs/Tables/rpg/soul_archetype_movement.xml`
- `Libs/Tables/rpg/soul_class.xml`
- `Libs/Tables/rpg/soul_combat_level.xml`
- `Libs/Tables/rpg/soul_crime_role.xml`
- `Libs/Tables/rpg/soul_ui_name.xml`
- `Libs/Tables/rpg/soul_vip_class.xml`
- `Libs/Tables/rpg/SoulPool.xml`
- `Libs/Tables/rpg/stat.xml`
- `Libs/Tables/rpg/statistic.xml`
- `Libs/Tables/rpg/statistic_group.xml`
- `Libs/Tables/rpg/statistic_type.xml`
- `Libs/Tables/rpg/statistic_unit.xml`
- `Libs/Tables/rpg/xp_change.xml`
- `Libs/Tables/shop/shop.xml`
- `Libs/Tables/skald/branch_type.xml`
- `Libs/Tables/skald/skald_character.xml`
- `Libs/Tables/text/language.xml`
- `Libs/Tables/time_of_day_profile.xml`
- `Libs/Tables/ui/achievement_rule_action.xml`
- `Libs/Tables/ui/codex_ui_layout.xml`
- `Libs/Tables/ui/codex_ui_page.xml`
- `Libs/Tables/ui/compass_mark_type.xml`
- `Libs/Tables/ui/cutscene.xml`
- `Libs/Tables/ui/ExtraRewards.xml`
- `Libs/Tables/ui/infotext_category.xml`
- `Libs/Tables/ui/menu_buttons.xml`
- `Libs/Tables/ui/menu_choices.xml`
- `Libs/Tables/ui/menu_confirmations.xml`
- `Libs/Tables/ui/menu_pages.xml`
- `Libs/Tables/ui/skiptime.xml`
- `Libs/Tables/ui/trophy_group.xml`
- `Libs/Tables/ui/tutorial.xml`
- `Libs/Tables/ui/ui_local_maps.xml`
- `Libs/Tables/ui/ui_map_label.xml`
