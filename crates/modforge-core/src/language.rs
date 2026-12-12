use crate::data_tables::LANGUAGES;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Language(pub usize);

impl Language {
    pub const NOT_VALID: Language = Language(0);
    pub const ENGLISH: Language = Language(4);

    pub fn all() -> impl Iterator<Item = Language> {
        (0..LANGUAGES.len()).map(Language)
    }
    /// Game languages + Hungarian/Slovak extras, without NOT_VALID.
    pub fn valid() -> impl Iterator<Item = Language> {
        Self::all().skip(1)
    }
    pub fn constant(&self) -> &'static str {
        LANGUAGES[self.0].0
    }
    /// English name, used in `<Name>_xml.pak` file names.
    pub fn name(&self) -> &'static str {
        LANGUAGES[self.0].1
    }
    pub fn display_name(&self) -> &'static str {
        LANGUAGES[self.0].2
    }
    pub fn iso_code(&self) -> &'static str {
        LANGUAGES[self.0].3
    }
    pub fn value(&self) -> i64 {
        LANGUAGES[self.0].4
    }
    pub fn from_name(name: &str) -> Option<Language> {
        Self::all().find(|l| l.constant() == name || l.name() == name)
    }
    pub fn from_display_name(name: &str) -> Option<Language> {
        Self::all().find(|l| l.display_name() == name)
    }
    pub fn from_iso_code(code: &str) -> Option<Language> {
        Self::all().find(|l| l.iso_code().eq_ignore_ascii_case(code))
    }
    /// UI localization file stem, e.g. `Chinese_Simplified`.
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
    }
}
