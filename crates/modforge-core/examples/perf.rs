#![allow(clippy::unwrap_used, reason = "benchmark example, known classes")]
//! Synthetic scale benchmark: base-game-sized item set (30k rows).
//! Run: cargo run --release -p modforge-core --example perf
use modforge_core::model::{Attribute, ItemEntry, ModData, ModItem};
use std::fmt::Write as _;
use std::time::Instant;

fn main() {
    let perk = ItemEntry::by_class("Perk").unwrap();
    let buff = ItemEntry::by_class("Buff").unwrap();
    let link = ItemEntry::by_class("PerkBuff").unwrap_or(perk);
    let mut items: Vec<ModItem> = Vec::new();
    for i in 0..30_000 {
        let mut item = ModItem::new(
            perk,
            format!("perk_{i:05}"),
            "Tables.pak:Libs/Tables/rpg/perk.xml",
        );
        if let Some(attrs) = item.attributes_mut() {
            attrs.push(Attribute::string("perk_name", format!("Perk Number {i}")));
            attrs.push(Attribute::string("buff_params", "strength+5,agility*1.5"));
        }
        items.push(item);
    }
    for i in 0..100 {
        let mut b = ModItem::new(
            buff,
            format!("buff_{i}"),
            "Tables.pak:Libs/Tables/rpg/buff.xml",
        );
        if let Some(attrs) = b.attributes_mut() {
            attrs.push(Attribute::string("buff_name", format!("Buff {i}")));
        }
        items.push(b);
        let mut l = ModItem::new(
            link,
            format!("perk_{i:05}"),
            "Tables.pak:Libs/Tables/rpg/perk_buff.xml",
        );
        if let Some(attrs) = l.attributes_mut() {
            attrs.push(Attribute::string("perk_id", format!("perk_{i:05}")));
            attrs.push(Attribute::string("buff_id", format!("buff_{i}")));
        }
        items.push(l);
    }

    // filter: old (lowercase allocs) vs new (alloc-free)
    let needle = "number 299";
    let t = Instant::now();
    let mut n = 0;
    for _ in 0..20 {
        n = items
            .iter()
            .filter(|i| {
                i.id.to_lowercase().contains(needle)
                    || i.display_label().to_lowercase().contains(needle)
            })
            .count();
    }
    println!("filter old x20: {:?} ({n} hits)", t.elapsed());
    let t = Instant::now();
    for _ in 0..20 {
        n = items
            .iter()
            .filter(|i| {
                modforge_core::util::contains_ignore_case(&i.id, needle)
                    || modforge_core::util::contains_ignore_case(i.display_label_ref(), needle)
            })
            .count();
    }
    println!("filter new x20: {:?} ({n} hits)", t.elapsed());

    // bundle over the full pool
    let pool: Vec<&ModItem> = items.iter().collect();
    let t = Instant::now();
    let mut size = 0;
    for _ in 0..20 {
        size = modforge_core::relations::bundle_refs(&items[42], &pool).len();
    }
    println!(
        "bundle x20 over {} pool: {:?} (size {size})",
        pool.len(),
        t.elapsed()
    );

    // batch add 5k into a mod already holding 5k
    let mut m = ModData::default();
    m.add_items(items.iter().take(5_000).cloned());
    let t = Instant::now();
    m.add_items(items.iter().skip(5_000).take(5_000).cloned());
    println!(
        "add_items 5k into 5k: {:?} ({} items)",
        t.elapsed(),
        m.items.len()
    );

    // XML table parse: 10k rows
    let mut xml = String::from("<database><perks version=\"1\">");
    for i in 0..10_000 {
        let _ = write!(xml,
            "<perk perk_id=\"p{i}\" perk_name=\"Perk {i}\" buff_params=\"strength+5\" level=\"3\"/>"
        );
    }
    xml.push_str("</perks></database>");
    let t = Instant::now();
    let mut sink = Vec::new();
    modforge_core::services::read_items_from_xml(
        xml.as_bytes(),
        "Tables.pak:Libs/Tables/rpg/perk.xml",
        &mut sink,
    );
    println!(
        "parse 10k-row table: {:?} ({} items)",
        t.elapsed(),
        sink.len()
    );

    // XML render: 10k rows through the shared tab renderer
    // (escape_xml_into: no per-attribute allocation).
    let doc = modforge_core::formats::GameXml {
        has_declaration: false,
        root: modforge_core::xml::parse_str(&xml).unwrap(),
    };
    let t = Instant::now();
    let mut bytes = 0;
    for _ in 0..20 {
        bytes = doc.serialize().len();
    }
    println!("render 10k-row xml x20: {:?} ({bytes} bytes)", t.elapsed());

    // Headless construction: Forge::new used to parse all 17
    // UI locales (~7 ms) and create the config dir; the GUI
    // now parses only the shown language + English.
    let dir = std::env::temp_dir().join("modforge-perf-forge");
    let t = Instant::now();
    for _ in 0..200 {
        std::hint::black_box(modforge_core::services::Forge::new(dir.clone()));
    }
    println!("Forge::new x200: {:?}", t.elapsed());
    let t = Instant::now();
    for _ in 0..200 {
        std::hint::black_box(modforge_core::localization::UiStrings::load());
    }
    println!("UiStrings::load (17 locales) x200: {:?}", t.elapsed());
    let hu = modforge_core::language::Language::from_iso_code("hu").unwrap();
    let t = Instant::now();
    for _ in 0..200 {
        std::hint::black_box(modforge_core::localization::UiStrings::load_for(hu));
    }
    println!("UiStrings::load_for(hu+en) x200: {:?}", t.elapsed());

    // Merge plan: two 15k-row mods, 3k ids duplicated across
    // two paths with identical bodies (the duplicate-id pass
    // used to rescan + retain over all merged items per group).
    let mut a = ModData::new("a", "a", "", "me", "1.0", "2026");
    let mut b = ModData::new("b", "b", "", "me", "1.0", "2026");
    for i in 0..15_000 {
        a.items.push(ModItem::new(
            perk,
            format!("perk_{i:05}"),
            "Tables.pak:Libs/Tables/rpg/perk.xml",
        ));
        let path = if i < 3_000 {
            "Other.pak:Libs/Tables/rpg/perk.xml"
        } else {
            "Tables.pak:Libs/Tables/rpg/perk.xml"
        };
        b.items
            .push(ModItem::new(perk, format!("perk_{i:05}"), path));
    }
    let t = Instant::now();
    let mut dup = 0;
    for _ in 0..5 {
        dup = modforge_core::mod_merge::plan(&[&a, &b], "")
            .stats
            .duplicate_ids;
    }
    println!(
        "merge plan 2x15k rows, 3k dup ids x5: {:?} ({dup} dup)",
        t.elapsed()
    );
}
