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
    pub const ENGLISH: Language = Language(&LANGUAGES[4]);

    pub fn all() -> impl Iterator<Item = Language> {
        LANGUAGES.iter().map(Language)
    }
    /// Game languages + Hungarian/Slovak/Vietnamese extras,
    /// without the not-valid entry.
    pub fn valid() -> impl Iterator<Item = Language> {
        Self::all().skip(1)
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
    /// By constant (`ENGLISH`), English name (`English`) or
    /// pak stem (`Chineses`), case-insensitive: authored
    /// spellings vary (`english_xml.pak` is valid input) and
    /// identity must not depend on their casing. Display
    /// always uses the canonical name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Language> {
        Self::all().find(|l| {
            l.constant().eq_ignore_ascii_case(name)
                || l.name().eq_ignore_ascii_case(name)
                || l.pak_stem().eq_ignore_ascii_case(name)
        })
    }
    #[must_use]
    pub fn from_display_name(name: &str) -> Option<Language> {
        Self::all().find(|l| l.display_name().to_lowercase() == name.trim().to_lowercase())
    }
    /// Any identity spelling a file/folder/config may carry:
    /// constant, English name, display name, pak stem or ISO
    /// code, case-insensitive, with `_`/`-`/parentheses
    /// treated as spaces (`CHINESE_SIMPLIFIED`,
    /// `chinese traditional`, `Čeština`, `en`). Valid
    /// languages only — the picker identity home, so
    /// `english.pak`, `ENGLISH_XML.PAK` and `czech/` all
    /// resolve to the one canonical [`Language`].
    #[must_use]
    pub fn from_any(name: &str) -> Option<Language> {
        let want = normalize_identity(name);
        if want.is_empty() {
            return None;
        }
        Self::valid().find(|l| {
            [
                l.constant(),
                l.name(),
                l.display_name(),
                l.pak_stem(),
                l.iso_code(),
            ]
            .iter()
            .any(|candidate| normalize_identity(candidate) == want)
        })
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
}

/// Identity comparison form: lowercased, `_`/`-`/parens as
/// spaces, runs collapsed (`Chinese (Simplified)` and
/// `CHINESE_SIMPLIFIED` both become `chinese simplified`).
fn normalize_identity(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.trim().chars() {
        let ch = match ch {
            '_' | '-' | '(' | ')' => ' ',
            _ => ch,
        };
        for lower in ch.to_lowercase() {
            if lower == ' ' && (out.is_empty() || out.ends_with(' ')) {
                continue;
            }
            out.push(lower);
        }
    }
    out.trim_end().to_owned()
}

impl Default for Language {
    fn default() -> Self {
        Language::ENGLISH
    }
}

#[cfg(test)]
mod tests;
