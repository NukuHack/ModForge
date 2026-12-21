//! Tests for `checks` (split out of `checks.rs` for readability).

use super::*;
use crate::model::{Icon, ItemEntry, ItemPath};

#[test]
fn structural_checks_beyond_tables() {
    let perk = ItemEntry::by_class("Perk").unwrap();
    let mut m = ModData::new("my_mod", "My Mod", "", "tester", "1.0", "2026");
    m.items
        .push(ModItem::new(perk, "dup", "Tables.pak:Libs/Tables/perk.xml"));
    m.items
        .push(ModItem::new(perk, "dup", "Tables.pak:Libs/Tables/perk.xml"));
    m.items
        .push(ModItem::new(perk, "", "Tables.pak:Libs/Tables/perk.xml"));
    m.push_icon(Icon {
        data: Vec::new(),
        path: ItemPath::parse("data.pak:Libs/UI/Textures/Icons/x.dds"),
    });
    // No game dir: catalog fails, structural findings still run.
    let findings = check_mod_items(&m, "/nonexistent-game-dir");
    let messages: Vec<&str> = findings.iter().map(|f| f.issue.message.as_str()).collect();
    assert!(
        messages.iter().any(|m| m.contains("duplicate Perk row id")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("empty id")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("no image data")),
        "{messages:?}"
    );
}
#[test]
fn broad_supports_wildcard_warns() {
    let mut m = ModData::new("my_mod", "My Mod", "", "tester", "1.0", "2026");
    for (supports, warns) in [
        (vec!["1.*"], true),
        (vec!["*"], true),
        (vec!["1*"], true),
        (vec!["1.5.*"], false),
        (vec!["1.5*"], false),
        (vec!["1.5.6"], false),
        (vec!["1.1.*", "1.5.*"], false),
    ] {
        m.supports_game_versions = supports.iter().map(ToString::to_string).collect();
        let findings = check_mod_items(&m, "/nonexistent-game-dir");
        let warned = findings.iter().any(|f| f.issue.check == Check::Manifest);
        assert_eq!(warned, warns, "{supports:?}");
    }
}
#[test]
fn digit_modid_warns_never_errors() {
    for (id, warns) in [("my_mod", false), ("zfast_forward_r3", true)] {
        let m = ModData::new(id, "My Mod", "", "tester", "1.0", "2026");
        let findings = check_mod_items(&m, "/nonexistent-game-dir");
        let digit: Vec<_> = findings
            .iter()
            .filter(|f| f.issue.message.contains("contains digits"))
            .collect();
        assert_eq!(!digit.is_empty(), warns, "{id}");
        assert!(
            digit.iter().all(|f| f.issue.severity == Severity::Warning),
            "{id}"
        );
    }
}
