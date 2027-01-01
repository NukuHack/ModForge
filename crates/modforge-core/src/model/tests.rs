//! Tests for `model` (split out of `model.rs` for readability).

#[test]
fn numeric_attrs_that_would_lose_information_stay_verbatim() {
    for value in ["1e-400", "-0", "-0.0", "5e999", "+3", "007"] {
        let attr = Attribute::create("x", value);
        assert_eq!(attr.serialize(), value, "{value}");
    }
    assert_eq!(Attribute::create("x", "0").serialize(), "0");
    assert_eq!(Attribute::create("x", "1.5").serialize(), "1.5");
    // buff_params segments that would lose information stay verbatim
    let attr = Attribute::create("buff_params", "a+5e999,b+1e-400,c+5junk,!!d+5,e+5,f+0");
    assert_eq!(
        attr.serialize(),
        "a+5e999,b+1e-400,c+5junk,!!d+5,e+5.0,f+0.0"
    );
}

use super::*;

#[test]
fn item_path_separates_pak_from_inner() {
    let p = ItemPath::parse("Tables.pak:Libs/Tables/rpg/perk.xml");
    assert_eq!(p.pak(), Some("Tables.pak"));
    assert_eq!(p.inner(), "Libs/Tables/rpg/perk.xml");
    assert_eq!(p.pak_stem(), Some("Tables"));
    assert_eq!(p.file_name(), "perk.xml");
    assert_eq!(p.to_string(), "Tables.pak:Libs/Tables/rpg/perk.xml");
    // Windows drive paths must not split at the drive colon
    let win = ItemPath::parse(r"C:\Games\KCD2\Data\Tables.pak");
    assert_eq!(win.pak(), None);
    assert_eq!(win.inner(), r"C:\Games\KCD2\Data\Tables.pak");
    let loose = ItemPath::parse("Libs/Tables/item.xml");
    assert_eq!(loose.pak(), None);
    assert_eq!(loose.to_string(), "Libs/Tables/item.xml");
}

#[test]
fn same_content_sees_attribute_edits_identity_eq_does_not() {
    let perk = ItemEntry::by_class("Perk").unwrap();
    let a = ModItem::with_attributes(
        perk,
        "p",
        "x.pak:a.xml",
        vec![Attribute::create("Name", "one")],
    );
    let mut b = a.clone();
    assert!(a.same_content(&b));
    b.attributes_mut().unwrap()[0] = Attribute::create("Name", "two");
    assert_eq!(a, b, "identity equality ignores attributes");
    assert!(!a.same_content(&b), "dirty/undo compare must not");
}

#[test]
fn attribute_create_and_serialize() {
    assert_eq!(Attribute::create("x", "true").serialize(), "true");
    assert_eq!(Attribute::create("x", "30.0").serialize(), "30");
    assert_eq!(Attribute::create("x", "-500.0").serialize(), "-500");
    assert_eq!(Attribute::create("Name", "sword").serialize(), "sword");
    assert_eq!(Attribute::create("list", "1 2 3").serialize(), "1 2 3");
    let names = Attribute::create("EquipmentSlotNames", "collar head_hood gloves");
    assert!(matches!(
        names.value,
        AttrValue::List(_, ListSeparator::Space)
    ));
    assert_eq!(names.serialize(), "collar head_hood gloves");
    // sparse enum: declared value round-trips, not ordinal
    let a = Attribute::create("ArmorArchetype", "106");
    assert_eq!(a.serialize(), "106");
    let a = Attribute::create("Class", "4");
    assert!(matches!(
        a.value,
        AttrValue::Enum {
            type_name: "WeaponClass",
            value: 4,
            ..
        }
    ));
    assert_eq!(a.serialize(), "4");
    // unknown enum value falls back to number
    assert_eq!(Attribute::create("AmmoClass", "99").serialize(), "99");
    let bp = Attribute::create("buff_params", "strength+25,agility*1.5,LimitSprint");
    assert_eq!(bp.serialize(), "strength+25.0,agility*1.5,LimitSprint");
}

#[test]
fn add_items_batch_replaces_and_appends() {
    let perk = ItemEntry::by_class("Perk").unwrap();
    let mut m = ModData::default();
    m.add_items((0..100).map(|i| ModItem::new(perk, format!("p{i}"), "x.pak:a.xml")));
    assert_eq!(m.items.len(), 100);
    // same class+id replaces in place, new ids append
    m.add_items([
        ModItem::new(perk, "p0", "x.pak:b.xml"),
        ModItem::new(perk, "p100", "x.pak:a.xml"),
    ]);
    assert_eq!(m.items.len(), 101);
    assert_eq!(m.items[0].path.inner(), "b.xml");
}

#[test]
fn get_icon_priority_exact_then_stem_then_case_insensitive() {
    let mut m = ModData::default();
    for path in ["icons/Sword.dds", "other/sword.png", "SWORD"] {
        m.push_icon(Icon {
            data: Vec::new(),
            path: ItemPath::parse(path),
        });
    }
    // exact stem beats case-insensitive matches
    assert_eq!(m.get_icon("sword").unwrap().path.inner(), "other/sword.png");
    // exact path wins outright
    assert_eq!(m.get_icon("SWORD").unwrap().path.inner(), "SWORD");
    // case-insensitive path beats case-insensitive stem
    assert_eq!(m.get_icon("sWoRd").unwrap().path.inner(), "SWORD");
    assert!(m.get_icon("axe").is_none());
}

#[test]
fn get_icon_indexed_path_matches_priority_and_invalidates() {
    // Above the index threshold, same priority rules;
    // mutations and clones must not serve stale icons.
    let mut m = ModData::default();
    for i in 0..64 {
        m.push_icon(Icon {
            data: Vec::new(),
            path: ItemPath::parse(&format!("icons/icon_{i}.dds")),
        });
    }
    m.push_icon(Icon {
        data: Vec::new(),
        path: ItemPath::parse("other/Sword.dds"),
    });
    m.push_icon(Icon {
        data: Vec::new(),
        path: ItemPath::parse("icons/sword.dds"),
    });
    assert_eq!(m.get_icon("sword").unwrap().path.inner(), "icons/sword.dds");
    assert_eq!(m.get_icon("SWORD").unwrap().path.inner(), "other/Sword.dds");
    assert_eq!(
        m.get_icon("icon_63").unwrap().path.inner(),
        "icons/icon_63.dds"
    );
    assert!(m.get_icon("axe").is_none());
    let mut clone = m.clone();
    clone.retain_icons(|i| i.path.inner() != "icons/sword.dds");
    assert_eq!(
        clone.get_icon("sword").unwrap().path.inner(),
        "other/Sword.dds"
    );
    // The original's shared index is untouched.
    assert_eq!(m.get_icon("sword").unwrap().path.inner(), "icons/sword.dds");
    m.set_icons(vec![]);
    assert!(m.get_icon("sword").is_none());
}

#[test]
fn console_command_grants_items_perks_and_buffs_only() {
    let command = |class: &str, id: &str| {
        ModItem::new(ItemEntry::by_class(class).unwrap(), id, "x.pak:a.xml").console_command()
    };
    assert_eq!(
        command("MeleeWeapon", "sword_01").as_deref(),
        Some("wh_cheat_addItem sword_01")
    );
    assert_eq!(
        command("Food", "bread").as_deref(),
        Some("wh_cheat_addItem bread")
    );
    assert_eq!(
        command("Storm", "storm_01").as_deref(),
        Some("wh_cheat_addItem storm_01")
    );
    assert_eq!(
        command("Perk", "perk_01").as_deref(),
        Some("#player.soul:AddPerk('perk_01')")
    );
    assert_eq!(
        command("Buff", "buff_01").as_deref(),
        Some("#player.soul:AddBuff('buff_01')")
    );
    // verbatim ids: quotes/backslashes cannot break out of the Lua string
    assert_eq!(
        command("Perk", r"o'brien\test").as_deref(),
        Some(r"#player.soul:AddPerk('o\'brien\\test')")
    );
    // rows that cannot be granted, and empty ids, get no command
    assert_eq!(command("Skill", "alchemy"), None);
    assert_eq!(command("PerkBuff", "x"), None);
    assert_eq!(command("MeleeWeapon", "  "), None);
}

#[test]
fn entries() {
    assert_eq!(ItemEntry::all().len(), 186);
    let companion = ItemEntry::by_class("PerkCompanion").unwrap();
    assert_eq!(
        (
            companion.id_key,
            companion.file_name,
            companion.xml_obj_name,
            companion.parent_name
        ),
        (
            "perk_id+forward_perk_id",
            "perk_companion",
            "perk_companion",
            "perk_companions"
        )
    );
    let perk = ItemEntry::by_class("Perk").unwrap();
    assert_eq!(
        (perk.id_key, perk.file_name, perk.parent_name),
        ("perk_id", "perk", "perks")
    );
    assert_eq!(display_name("NPCTool"), "NPC Tool");
    assert_eq!(display_name("MeleeWeapon"), "Melee Weapon");
}

#[test]
fn storm_label_is_path_not_generated_id() {
    let entry = ItemEntry::by_class("Storm").unwrap();
    let item = ModItem::new_storm(
        entry,
        "storm_0123abcd",
        "Tables.pak:Libs/Storm/storm__my_mod.xml",
        crate::storm::Storm::default(),
    );
    assert_eq!(item.display_label_ref(), "Libs/Storm/storm__my_mod.xml");
    assert_eq!(item.display_label(), "Libs/Storm/storm__my_mod.xml");
    // Identity surfaces keep the generated id verbatim.
    assert_eq!(item.id, "storm_0123abcd");
    assert!(item.details().contains("ID:    storm_0123abcd"));
    // A pathless storm still labels by id, never blank.
    let bare = ModItem::new_storm(entry, "storm_0123abcd", "", crate::storm::Storm::default());
    assert_eq!(bare.display_label_ref(), "storm_0123abcd");
}
