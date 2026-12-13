use crate::data_tables::{LanguageInfo, LANGUAGES};

/// A game language: a reference into the [`LANGUAGES`] table, not an
/// index that could point anywhere.
#[derive(Debug, Clone, Copy)]
pub struct Language(&'static LanguageInfo);

impl PartialEq for Language {
    fn eq(&self, other: &Self) -> bool {
        self.0.value == other.0.value
    }
}
impl Eq for Language {}
impl std::hash::Hash for Language {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.value.hash(state);
    }
}
impl PartialOrd for Language {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Language {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.value.cmp(&other.0.value)
    }
}

impl Language {
    pub const NOT_VALID: Language = Language(&LANGUAGES[0]);
    pub const ENGLISH: Language = Language(&LANGUAGES[4]);

    pub fn all() -> impl Iterator<Item = Language> {
        LANGUAGES.iter().map(Language)
    }
    /// Game languages + Hungarian/Slovak extras, without `NOT_VALID`.
    pub fn valid() -> impl Iterator<Item = Language> {
        Self::all().skip(1)
    }
    #[must_use]
    pub const fn info(&self) -> &'static LanguageInfo {
        self.0
    }
    #[must_use]
    pub const fn constant(&self) -> &'static str {
        self.0.constant
    }
    /// English name, used in `<Name>_xml.pak` file names.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.0.name
    }
    #[must_use]
    pub const fn display_name(&self) -> &'static str {
        self.0.display_name
    }
    #[must_use]
    pub const fn iso_code(&self) -> &'static str {
        self.0.iso_code
    }
    #[must_use]
    pub const fn value(&self) -> i64 {
        self.0.value
    }
    #[must_use]
    pub fn from_name(name: &str) -> Option<Language> {
        Self::all().find(|l| l.constant() == name || l.name() == name)
    }
    #[must_use]
    pub fn from_display_name(name: &str) -> Option<Language> {
        Self::all().find(|l| l.display_name() == name)
    }
    #[must_use]
    pub fn from_iso_code(code: &str) -> Option<Language> {
        Self::all().find(|l| l.iso_code().eq_ignore_ascii_case(code))
    }
    /// Stem of the game's `<stem>_xml.pak` localization pak. `CryEngine`
    /// uses `Chineses`/`Chineset`, not the display names.
    #[must_use]
    pub fn pak_stem(&self) -> &'static str {
        match self.constant() {
            "CHINESE_SIMPLIFIED" => "Chineses",
            "CHINESE_TRADITIONAL" => "Chineset",
            _ => self.name(),
        }
    }
    /// UI localization file stem, e.g. `Chinese_Simplified`.
    #[must_use]
    pub fn ui_file_stem(&self) -> String {
        self.name()
            .replace([' ', '(', ')'], "_")
            .trim_matches('_')
            .replace("__", "_")
    }
}

impl Default for Language {
    fn default() -> Self {
        Language::ENGLISH
    }
}

#[cfg(test)]
mod tests {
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
            Language::from_iso_code("zh-CN").unwrap().ui_file_stem(),
            "Chinese_Simplified"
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
        assert!(Language::ENGLISH > Language::NOT_VALID);
    }
}
