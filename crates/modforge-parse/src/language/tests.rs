//! Tests for `language` (split out of `language.rs` for readability).

use super::*;

#[test]
fn languages() {
    assert_eq!(Language::valid().count(), 18);
    assert_eq!(
        Language::from_iso_code("ZH-cn").unwrap().name(),
        "Chinese (Simplified)"
    );
    assert_eq!(Language::from_any("ENGLISH"), Some(Language::ENGLISH));
    assert_eq!(Language::from_any("Magyar").unwrap().iso_code(), "hu");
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

#[test]
fn language_identity_is_case_insensitive() {
    // english_xml.pak / ENGLISH.PAK / czech_xml.pak are the
    // same language identity; display canonicalizes.
    for name in ["english", "ENGLISH", "English", "en", "EN"] {
        assert_eq!(Language::from_any(name), Some(Language::ENGLISH), "{name}");
    }
    assert_eq!(Language::from_any("english"), Some(Language::ENGLISH));
    assert_eq!(
        Language::from_any("chineses").unwrap().pak_stem(),
        "Chineses"
    );
    assert_eq!(
        Language::from_any("CHINESE_SIMPLIFIED").unwrap().pak_stem(),
        "Chineses"
    );
    assert_eq!(
        Language::from_any("chinese traditional")
            .unwrap()
            .pak_stem(),
        "Chineset"
    );
    assert_eq!(Language::from_any("magyar").unwrap().iso_code(), "hu");
    assert_eq!(Language::from_any("Čeština").unwrap().name(), "Czech");
    assert_eq!(Language::from_any("klingon"), None);
    // The not-valid table entry is not an identity:
    // from_any searches valid languages only.
    assert_eq!(Language::from_any("NOT_VALID"), None);
    assert_eq!(Language::from_any("Not valid"), None);
    // Mod-added Vietnamese, any casing/spelling.
    for name in ["Vietnamese", "vietnamese", "VIETNAMESE", "vi", "Tiếng Việt"] {
        let lang = Language::from_any(name).unwrap();
        assert_eq!(lang.pak_stem(), "Vietnamese", "{name}");
        assert_eq!(lang.display_name(), "Tiếng Việt", "{name}");
    }
}
