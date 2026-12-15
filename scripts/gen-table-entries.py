#!/usr/bin/env python3
"""Generate typed registry entries for the Tables.pak tables that used
to be roadmap "not yet covered" (now covered; this script is how the
generated block in data_tables.rs was derived and can be re-derived).

Reads the retail Tables.pak (a zip): for each table file below, the
row element tag, parent table tag, table version and tree-ness come
from the data itself; the id key comes from the primary key declared
in Libs/Tables/schema0.xsd (composite keys become "a+b"), falling
back to a verified-unique id/name attribute when the schema key is
absent from the shipped data (money_change, statistic, ...).

Usage:
    python3 scripts/gen-table-entries.py Tables.pak > entries.rs
    # then replace the BEGIN/END GENERATED block in
    # crates/modforge-core/src/data_tables.rs
"""

import collections
import re
import sys
import zipfile
import xml.etree.ElementTree as ET

# Table files covered by the generated block (the old roadmap list,
# minus time_of_day_profile.xml which was already registered).
TABLE_FILES = [
    "Libs/Tables/item/armor_archetype2body_subpart.xml",
    "Libs/Tables/item/attachment_slot.xml",
    "Libs/Tables/item/clothing_preset.xml",
    "Libs/Tables/item/EquipmentPresetFilter.xml",
    "Libs/Tables/minigame/AlchemyCrushableSpecialIngredient.xml",
    "Libs/Tables/minigame/AlchemyFeedback.xml",
    "Libs/Tables/minigame/AlchemyPotionBase.xml",
    "Libs/Tables/minigame/AlchemyRecipe.xml",
    "Libs/Tables/minigame/AlchemyRecipeStepType.xml",
    "Libs/Tables/minigame/BlacksmithTemperatures.xml",
    "Libs/Tables/minigame/BlacksmithWorkpieces.xml",
    "Libs/Tables/minigame/forge_asset.xml",
    "Libs/Tables/minigame/forge_slot.xml",
    "Libs/Tables/minigame/forge_slot_prerequisite.xml",
    "Libs/Tables/minigame/forge_wardrobe_item_filter.xml",
    "Libs/Tables/music/music_world_quantity.xml",
    "Libs/Tables/player.xml",
    "Libs/Tables/rpg/achievement.xml",
    "Libs/Tables/rpg/angriness_enum.xml",
    "Libs/Tables/rpg/angriness_flag.xml",
    "Libs/Tables/rpg/angriness_type.xml",
    "Libs/Tables/rpg/barber_option.xml",
    "Libs/Tables/rpg/buff_ai_tag.xml",
    "Libs/Tables/rpg/buff_class.xml",
    "Libs/Tables/rpg/buff_exclusivity.xml",
    "Libs/Tables/rpg/buff_family.xml",
    "Libs/Tables/rpg/buff_implementation.xml",
    "Libs/Tables/rpg/buff_lifetime.xml",
    "Libs/Tables/rpg/buff_ui_type.xml",
    "Libs/Tables/rpg/buff_ui_visibility.xml",
    "Libs/Tables/rpg/crime.xml",
    "Libs/Tables/rpg/game_over.xml",
    "Libs/Tables/rpg/game_over_type.xml",
    "Libs/Tables/rpg/gender.xml",
    "Libs/Tables/rpg/location.xml",
    "Libs/Tables/rpg/location2perk.xml",
    "Libs/Tables/rpg/location_category.xml",
    "Libs/Tables/rpg/money_change.xml",
    "Libs/Tables/rpg/morale_change.xml",
    "Libs/Tables/rpg/perk_combat_technique.xml",
    "Libs/Tables/rpg/perk_recipe.xml",
    "Libs/Tables/rpg/perk_rpg_param_override.xml",
    "Libs/Tables/rpg/perk_soul_ability.xml",
    "Libs/Tables/rpg/perk_visibility.xml",
    "Libs/Tables/rpg/poi_type.xml",
    "Libs/Tables/rpg/poi_type2perk.xml",
    "Libs/Tables/rpg/race.xml",
    "Libs/Tables/rpg/reading_spot_type.xml",
    "Libs/Tables/rpg/relationship_flag.xml",
    "Libs/Tables/rpg/reputation_change_target.xml",
    "Libs/Tables/rpg/reputation_condition.xml",
    "Libs/Tables/rpg/role.xml",
    "Libs/Tables/rpg/rpg_context_tag.xml",
    "Libs/Tables/rpg/rpg_context_type.xml",
    "Libs/Tables/rpg/rpg_damage_type.xml",
    "Libs/Tables/rpg/rpg_movement_type.xml",
    "Libs/Tables/rpg/rpg_sound.xml",
    "Libs/Tables/rpg/skill.xml",
    "Libs/Tables/rpg/skill2item_category.xml",
    "Libs/Tables/rpg/skill_category.xml",
    "Libs/Tables/rpg/skill_check_difficulty.xml",
    "Libs/Tables/rpg/skill_lesson_level.xml",
    "Libs/Tables/rpg/skill_teacher.xml",
    "Libs/Tables/rpg/skiptime_type.xml",
    "Libs/Tables/rpg/sleeping_spot_type.xml",
    "Libs/Tables/rpg/social_class.xml",
    "Libs/Tables/rpg/soul.xml",
    "Libs/Tables/rpg/soul2perk.xml",
    "Libs/Tables/rpg/soul2skald_skill.xml",
    "Libs/Tables/rpg/soul2skald_soul_stat.xml",
    "Libs/Tables/rpg/soul_ability.xml",
    "Libs/Tables/rpg/soul_archetype.xml",
    "Libs/Tables/rpg/soul_archetype_movement.xml",
    "Libs/Tables/rpg/soul_class.xml",
    "Libs/Tables/rpg/soul_combat_level.xml",
    "Libs/Tables/rpg/soul_crime_role.xml",
    "Libs/Tables/rpg/soul_ui_name.xml",
    "Libs/Tables/rpg/soul_vip_class.xml",
    "Libs/Tables/rpg/SoulPool.xml",
    "Libs/Tables/rpg/stat.xml",
    "Libs/Tables/rpg/statistic.xml",
    "Libs/Tables/rpg/statistic_group.xml",
    "Libs/Tables/rpg/statistic_type.xml",
    "Libs/Tables/rpg/statistic_unit.xml",
    "Libs/Tables/rpg/xp_change.xml",
    "Libs/Tables/shop/shop.xml",
    "Libs/Tables/skald/branch_type.xml",
    "Libs/Tables/skald/skald_character.xml",
    "Libs/Tables/text/language.xml",
    "Libs/Tables/ui/achievement_rule_action.xml",
    "Libs/Tables/ui/codex_ui_layout.xml",
    "Libs/Tables/ui/codex_ui_page.xml",
    "Libs/Tables/ui/compass_mark_type.xml",
    "Libs/Tables/ui/cutscene.xml",
    "Libs/Tables/ui/ExtraRewards.xml",
    "Libs/Tables/ui/infotext_category.xml",
    "Libs/Tables/ui/menu_buttons.xml",
    "Libs/Tables/ui/menu_choices.xml",
    "Libs/Tables/ui/menu_confirmations.xml",
    "Libs/Tables/ui/menu_pages.xml",
    "Libs/Tables/ui/skiptime.xml",
    "Libs/Tables/ui/trophy_group.xml",
    "Libs/Tables/ui/tutorial.xml",
    "Libs/Tables/ui/ui_local_maps.xml",
    "Libs/Tables/ui/ui_map_label.xml",
]

# Id keys where neither the schema PK nor the unique-attribute
# heuristic gives the semantically right identity.
ID_OVERRIDES = {
    "PlayerData": ["PlayerId"],
    "perk_combat_technique": ["perk_id", "combat_technique_id"],
    "perk_recipe": ["perk_id", "recipe_id"],
}

# Classes shown in the Items type dropdown. The rest are loaded,
# searchable and editable, but are lookup/join/enum tables that would
# flood the dropdown (same convention as the hand-written registry).
SHOW_IN_DISPLAY = {
    "AttachmentSlot", "ClothingPreset", "EquipmentPresetFilter",
    "AlchemyCrushableSpecialIngredient", "AlchemyFeedback",
    "AlchemyPotionBase", "AlchemyRecipe", "AlchemyRecipeStepType",
    "BlacksmithTemperature", "BlacksmithWorkpiece", "ForgeAsset",
    "ForgeSlot", "WorldQuantity", "PlayerData", "Achievement",
    "BarberOption", "Crime", "GameOver", "Location", "PoiType",
    "Role", "Skill", "SkillTeacher", "SocialClass", "Soul",
    "SoulArchetype", "StaticSoulPool", "Stat", "Statistic",
    "ShopData", "SkaldCharacter", "Language", "ExtraRewardData",
    "MenuButton", "MenuChoice", "MenuConfirmation", "MenuPage",
    "Skiptime", "RenderedCutscene", "FaderCutscene", "SkipTimeCutscene",
    "TrackViewCutscene", "IngameCutscene", "FastTravelCutscene",
    "TextCutscene", "CreditsCutscene", "PopupTutorial", "OverlayTutorial",
}


def parse(data: bytes):
    # Shipped files declare us-ascii but contain UTF-8 in comments.
    data = data.replace(b'encoding="us-ascii"', b'encoding="utf-8"')
    return ET.fromstring(data)


def pascal(tag: str) -> str:
    out = ""
    for part in re.split(r"[_\-\s]+", tag):
        if not part:
            continue
        part = re.sub(r"(\d)([a-z])", lambda m: m.group(1) + m.group(2).upper(), part)
        out += part[0].upper() + part[1:]
    return out


def schema_primary_keys(zf: zipfile.ZipFile):
    """(table, row) -> [key fields] from schema0.xsd PrimaryKeys."""
    ns = {"xs": "http://www.w3.org/2001/XMLSchema"}
    root = parse(zf.read("Libs/Tables/schema0.xsd"))
    keys = {}
    for element in root.iter():
        if not element.tag.endswith("}element"):
            continue
        for key in element:
            if not key.tag.endswith("}key"):
                continue
            key_type = [v for k, v in key.attrib.items() if k.endswith("keyType")]
            if key_type and key_type[0] != "PrimaryKey":
                continue
            selector = key.find("xs:selector", ns)
            fields = [f.get("xpath").lstrip("@") for f in key.findall("xs:field", ns)]
            if selector is not None and fields:
                keys[(element.get("name"), selector.get("xpath"))] = fields
    return keys


def unique_id_attr(rows, tag):
    """Best verified-unique id/name attribute, or None."""
    common = set.intersection(*[set(r.attrib) for r in rows]) if rows else set()
    candidates = []
    for attr in common:
        values = [r.get(attr) for r in rows]
        if not all(values) or len(set(values)) != len(values):
            continue
        if attr.endswith("_id") or attr in ("Id", "id") or attr.endswith("Id"):
            score = 0
        elif attr in ("Name", "name") or attr == f"{tag}_name":
            score = 1
        elif attr.endswith("_name"):
            score = 2
        else:
            score = 3
        candidates.append((score, attr))
    return sorted(candidates)[0][1] if candidates else None


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    zf = zipfile.ZipFile(sys.argv[1])
    primary_keys = schema_primary_keys(zf)
    seen_tags = set()
    for rel in TABLE_FILES:
        root = parse(zf.read(rel))
        stem = rel.rsplit("/", 1)[-1].removesuffix(".xml")
        for table in root:
            by_tag = collections.defaultdict(list)
            for row in table:
                by_tag[row.tag].append(row)
            for tag, rows in by_tag.items():
                assert tag not in seen_tags, f"duplicate row tag {tag}"
                seen_tags.add(tag)
                fields = ID_OVERRIDES.get(tag) or primary_keys.get((table.tag, tag))
                # Schema key absent from shipped data: fall back.
                if fields and not all(all(r.get(f) for f in fields) for r in rows):
                    fields = None
                if not fields:
                    attr = unique_id_attr(rows, tag)
                    if attr:
                        fields = [attr]
                    else:
                        idish = [
                            a for a in rows[0].attrib
                            if a.endswith("_id") or a in ("Id", "id", "Name", "name")
                        ]
                        fields = idish[:3] or list(rows[0].attrib)[:2]
                values = [tuple(r.get(f, "") for f in fields) for r in rows]
                assert len(set(values)) == len(values), (
                    f"{rel} {tag}: id {fields} not unique "
                    f"({len(set(values))}/{len(values)})"
                )
                cls = pascal(tag)
                id_key = "+".join(fields)
                print(
                    "    ItemEntry { "
                    f'class: "{cls}", id_key: "{id_key}", '
                    f'file_name: "{stem}", xml_obj_name: "{tag}", '
                    f'parent_name: "{table.tag}", '
                    f'table_version: "{table.get("version", "1")}", '
                    f'show_in_display: {str(cls in SHOW_IN_DISPLAY).lower()}, '
                    # is_tree always: preserve child elements mods may add,
                    # even where vanilla rows are attribute-only.
                    'is_tree: true },'
                )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
