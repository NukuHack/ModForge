//! Tests for `language` (split out of `language.rs` for readability).

use super::*;

#[test]
fn languages() {
    assert_eq!(Language::valid().count(), 17);
    assert_eq!(
        Language::from_iso_code("ZH-cn").unwrap().name(),
        "Chinese (Simplified)"
    );
    assert_eq!(Language::from_name("ENGLISH"), Some(Language::ENGLISH));
    assert_eq!(
        Language::from_display_name("Magyar").unwrap().iso_code(),
        "hu"
    );
    assert_eq!(
        Language::from_iso_code("zh-CN").unwrap().pak_stem(),
        "Chineses"
    );
    assert_eq!(
        Language::from_iso_code("zh-TW").unwrap().pak_stem(),
        "Chineset"
    );
    assert_eq!(Language::ENGLISH.pak_stem(), "English");
}
