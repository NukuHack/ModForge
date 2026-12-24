//! `LANGUAGES` table (split out of `data_tables.rs` so the
//! type definitions stay readable; rows are data, diff them as data).

use super::LanguageInfo;

#[rustfmt::skip]
// Rows: (constant, name, display_name, iso_code, value).
pub static LANGUAGES: &[LanguageInfo] = &[
    LanguageInfo::new("NOT_VALID", "Not valid", "unavailable", "n/a", 0),
    LanguageInfo::new("CHINESE_SIMPLIFIED", "Chinese (Simplified)", "简体中文", "zh-CN", 1),
    LanguageInfo::new("CHINESE_TRADITIONAL", "Chinese (Traditional)", "繁體中文", "zh-TW", 2),
    LanguageInfo::new("CZECH", "Czech", "Čeština", "cs", 3),
    LanguageInfo::new("ENGLISH", "English", "English", "en", 4),
    LanguageInfo::new("FRENCH", "French", "Français", "fr", 5),
    LanguageInfo::new("GERMAN", "German", "Deutsch", "de", 6),
    LanguageInfo::new("ITALIAN", "Italian", "Italiano", "it", 7),
    LanguageInfo::new("JAPANESE", "Japanese", "日本語", "ja", 8),
    LanguageInfo::new("KOREAN", "Korean", "한국어", "ko", 9),
    LanguageInfo::new("POLISH", "Polish", "Polski", "pl", 10),
    LanguageInfo::new("PORTUGUESE", "Portuguese", "Português", "pt", 11),
    LanguageInfo::new("RUSSIAN", "Russian", "Русский", "ru", 12),
    LanguageInfo::new("SPANISH", "Spanish", "Español", "es", 13),
    LanguageInfo::new("TURKISH", "Turkish", "Türkçe", "tr", 14),
    LanguageInfo::new("UKRAINIAN", "Ukrainian", "Українська", "uk", 15),
    LanguageInfo::new("HUNGARIAN", "Hungarian", "Magyar", "hu", 16),
    LanguageInfo::new("SLOVAK", "Slovak", "Slovenčina", "sk", 17),
    // Mod-added localization (Vietnamese_xml.pak ships in
    // community translations), handled like every other
    // language on load/save; no bundled UI translation, so
    // the UI falls back to English for it.
    LanguageInfo::new("VIETNAMESE", "Vietnamese", "Tiếng Việt", "vi", 18),
];
