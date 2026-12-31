//! Audio page core: collect audio files from a source (the
//! game install, a mod folder, a folder, or a single
//! pak/file) by name + size without decompressing — voiceover
//! paks are gigabytes, so bytes are read on play/clone only.
//! Playable `.ogg`/`.wav` (what rodio decodes here) plus
//! `.bank` FMOD containers are listed; banks are not playable
//! (UiSound events live inside them) but clone/extract like
//! any other entry. Census of a real install (2026-12-24):
//! 345 `.bank` in `Data/Sounds.pak`, 225 `.ogg` in `Data`,
//! 299,892 voiceover `.ogg` in `Localization`, no
//! `.fsb`/`.wem`/`.mp3`/`.flac` in vanilla.

use crate::error::{Error, Result};
use crate::language::Language;
use std::path::{Path, PathBuf};

/// One audio file found on disk or in a pak, for browsing,
/// playing, and cloning into a mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedAudio {
    /// Path inside its source. Voiceover from a
    /// `Localization/` pak or loose folder carries the
    /// `Localization/` prefix (`Localization/dialog/x.ogg`);
    /// loose files under a mod/game folder carry their
    /// root-relative path (`Data/...` included); other pak
    /// entries keep their bare inner path. Clone/extract
    /// destinations derive from this (see
    /// [`CollectedAudio::mod_clone_rel`] /
    /// [`CollectedAudio::extract_rel`]).
    pub inner: String,
    /// Display source: pak file name, or empty for loose files.
    pub source: String,
    /// Pak the entry lives in; `None` for loose files.
    pub pak: Option<PathBuf>,
    /// Loose file on disk; `None` for pak entries.
    pub loose: Option<PathBuf>,
    /// Uncompressed size in bytes.
    pub size: u64,
    /// Collected from a `Localization/` source (voiceover):
    /// the `Localization/` inner prefix is ours, added for
    /// truthful display/clone routing, and is not part of
    /// the pak entry name. An authored entry that merely
    /// starts with `Localization/` inside some other pak
    /// keeps `false` and reads back verbatim.
    pub localization: bool,
    /// Held bytes when the mod folder is gone after a
    /// full load: read/play fallback, disk wins.
    pub held: Option<std::sync::Arc<[u8]>>,
}

impl crate::pak::Collected for CollectedAudio {
    fn source(&self) -> &str {
        &self.source
    }
    fn inner(&self) -> &str {
        &self.inner
    }
    fn loose(&self) -> Option<&Path> {
        self.loose.as_deref()
    }
    fn pak(&self) -> Option<&Path> {
        self.pak.as_deref()
    }
    fn size(&self) -> u64 {
        self.size
    }
    fn held(&self) -> Option<std::sync::Arc<[u8]>> {
        self.held.clone()
    }
}

impl CollectedAudio {
    /// Extension without the dot, as written ("" when none).
    #[must_use]
    pub fn extension(&self) -> &str {
        crate::util::extension_of(&self.inner).unwrap_or("")
    }

    /// Search match over inner path/source, alloc-free; runs
    /// only on search change (indices are cached by the GUI).
    #[must_use]
    pub fn matches_search(&self, needle: &str) -> bool {
        needle.is_empty()
            || crate::util::contains_ignore_case(&self.inner, needle)
            || crate::util::contains_ignore_case(&self.source, needle)
    }

    /// Whether the player can decode this entry (`.bank`
    /// containers list but do not play).
    #[must_use]
    pub fn playable(&self) -> bool {
        is_playable_audio(&self.inner)
    }

    /// Voice language of a localization row, derived from
    /// where it was collected: the voiceover pak name
    /// (`english.pak`, text-style `English_xml.pak`), a
    /// `Localization/<Language>/...` inner or on-disk path
    /// segment. `None` for non-localization rows and for
    /// localization rows with no language marker (loose
    /// `Localization/Dialog/x.ogg`).
    #[must_use]
    pub fn language(&self) -> Option<Language> {
        if !self.localization {
            return None;
        }
        // Pak stem first: it is the game's own naming, in
        // whatever casing it was authored (`ENGLISH.PaK`,
        // `czech_XML.PAK` are the canonical language).
        let stem = strip_suffix_ci(&self.source, ".pak").unwrap_or(&self.source);
        let stem = strip_suffix_ci(stem, "_xml").unwrap_or(stem);
        if let Some(lang) = Language::from_any(stem) {
            return Some(lang);
        }
        if let Some(rest) = strip_prefix_ci(&self.inner, "Localization/")
            .or_else(|| strip_prefix_ci(&self.inner, r"Localization\"))
            && let Some(seg) = rest.split(['/', '\\']).next()
            && let Some(lang) = Language::from_any(seg)
        {
            return Some(lang);
        }
        // Pak/loose path: first language-named segment after
        // a Localization folder (Localization/English/…,
        // Localization/english_xml.pak, loose dialog trees).
        let path = self.pak.as_deref().or(self.loose.as_deref())?;
        let mut after_localization = false;
        for component in path.components() {
            let name = component.as_os_str().to_string_lossy();
            if after_localization {
                let stem = strip_suffix_ci(&name, ".pak").unwrap_or(&name);
                let stem = strip_suffix_ci(stem, "_xml").unwrap_or(stem);
                if let Some(lang) = Language::from_any(stem) {
                    return Some(lang);
                }
            }
            after_localization |= name.eq_ignore_ascii_case("Localization");
        }
        None
    }

    /// The entry name as stored inside its pak: the
    /// `Localization/` prefix on voiceover rows is source
    /// truth, not part of the pak entry name.
    #[must_use]
    pub fn pak_entry_inner(&self) -> &str {
        if self.localization {
            strip_prefix_ci(&self.inner, "Localization/").unwrap_or(&self.inner)
        } else {
            &self.inner
        }
    }

    /// Mod-relative clone destination: voiceover lands under
    /// `Localization/` preserving its inner path, everything
    /// else under `Data/` (a loose file's existing `Data/`
    /// prefix is not doubled).
    #[must_use]
    pub fn mod_clone_rel(&self) -> String {
        // Top folder canonicalizes on write (`LOCALIZATION/…`
        // clones under `Localization/…`); the rest of the
        // authored path is verbatim.
        if let Some(rest) = strip_prefix_ci(&self.inner, "Localization/") {
            format!("Localization/{rest}")
        } else if self.localization {
            format!("Localization/{}", self.inner)
        } else if let Some(rest) = strip_prefix_ci(&self.inner, "Data/") {
            format!("Data/{rest}")
        } else {
            format!("Data/{}", self.inner)
        }
    }

    /// Extract destination relative to the chosen folder:
    /// voiceover keeps `Localization/...`, a loose `Data/`
    /// prefix is stripped (the historical extract shape),
    /// bare inner paths stay bare.
    #[must_use]
    pub fn extract_rel(&self) -> String {
        if let Some(rest) = strip_prefix_ci(&self.inner, "Localization/") {
            format!("Localization/{rest}")
        } else {
            strip_prefix_ci(&self.inner, "Data/")
                .unwrap_or(&self.inner)
                .to_owned()
        }
    }
}

/// Case-insensitive `prefix` strip (prefix is ASCII with a
/// trailing `/`); the remainder keeps its original casing.
fn strip_prefix_ci<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    (path.len() > prefix.len()
        && path.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes()))
    .then(|| &path[prefix.len()..])
}

fn strip_suffix_ci<'a>(path: &'a str, suffix: &str) -> Option<&'a str> {
    (path.len() > suffix.len()
        && path.as_bytes()[path.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes()))
    .then(|| &path[..path.len() - suffix.len()])
}

/// Which rows the Audio list shows by origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AudioSourceFilter {
    #[default]
    All,
    Localization,
    NonLocalization,
}

impl AudioSourceFilter {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            AudioSourceFilter::All => "All",
            AudioSourceFilter::Localization => "Only localization",
            AudioSourceFilter::NonLocalization => "Only non-localization",
        }
    }
}

/// Audio list filter: search text composes with a voice
/// language and an origin scope. The language filters
/// localization rows only — non-localization rows have no
/// language, so they follow the source picker alone:
/// English + All shows English voiceover plus Data sounds,
/// English + Only localization shows just the voiceover,
/// English + Only non-localization shows just Data sounds.
/// Localization rows with no derivable language show only
/// under language All.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioFilter {
    pub language: Option<Language>,
    pub source: AudioSourceFilter,
}

impl AudioFilter {
    #[must_use]
    pub fn matches(&self, entry: &CollectedAudio, search: &str) -> bool {
        let in_scope = match self.source {
            AudioSourceFilter::All => true,
            AudioSourceFilter::Localization => entry.localization,
            AudioSourceFilter::NonLocalization => !entry.localization,
        };
        if !in_scope {
            return false;
        }
        if entry.localization
            && let Some(language) = self.language
            && entry.language() != Some(language)
        {
            return false;
        }
        entry.matches_search(search)
    }
}

/// Languages actually present in a collected list (for the
/// picker: derived from the load, never a hardcoded list
/// that can drift from the install), in table order.
#[must_use]
pub fn audio_languages(entries: &[CollectedAudio]) -> Vec<Language> {
    let mut found: Vec<Language> = Vec::new();
    for entry in entries {
        if let Some(lang) = entry.language()
            && !found.contains(&lang)
        {
            found.push(lang);
        }
    }
    found.sort();
    found
}

/// Playable audio (what rodio decodes here): the one
/// predicate the collector and the Items relation
/// classifier share (was re-derived as `.ogg`/`.wav`
/// ends-with checks in the GUI).
#[must_use]
pub fn is_playable_audio(name: &str) -> bool {
    crate::util::ends_with_ignore_case(name, ".ogg")
        || crate::util::ends_with_ignore_case(name, ".wav")
}

/// Listed in the Audio kind: playable audio plus `.bank`
/// FMOD containers (listed/cloneable, not playable — the
/// UiSound events live inside them, so hiding the banks
/// made `Data/Sounds.pak` invisible). Deliberately separate
/// from [`is_playable_audio`], whose semantics the Items
/// relation classifier relies on.
#[must_use]
pub fn is_listed_audio(name: &str) -> bool {
    is_playable_audio(name) || crate::util::ends_with_ignore_case(name, ".bank")
}

/// Collect every listed audio file under `root`: a single
/// audio file, a single `.pak`, or a directory tree (loose
/// files plus audio entries inside every `.pak`, recursively
/// — a mod folder works, its `Localization/` voiceover paks
/// included). Pak entries come from central directories
/// only; paks run in parallel across cores, largest first.
/// Sorted by location. Returns the files plus how many paks
/// were unreadable.
#[must_use]
pub fn collect_audio(root: &Path) -> (Vec<CollectedAudio>, usize) {
    crate::pak::collect_kind(
        root,
        is_listed_audio,
        &|path, inner| {
            // Voiceover loose shapes, any casing: under
            // <root>/Localization/ (inner carries the
            // prefix), root is the Localization folder
            // itself, or a single file opened from inside
            // one. An ancestor folder merely named
            // Localization higher up does not count.
            let root_is_localization = root
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("Localization"));
            let single_in_localization = root.is_file()
                && path.ancestors().skip(1).take(2).any(|a| {
                    a.file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case("Localization"))
                });
            let localization = strip_prefix_ci(&inner, "Localization/").is_some()
                || root_is_localization
                || single_in_localization;
            let inner = if localization && strip_prefix_ci(&inner, "Localization/").is_none() {
                format!("Localization/{inner}")
            } else {
                inner
            };
            std::fs::metadata(path).ok().map(|meta| CollectedAudio {
                inner,
                source: String::new(),
                pak: None,
                loose: Some(path.to_path_buf()),
                size: meta.len(),
                localization,
                held: None,
            })
        },
        &|pak, out| collect_audio_from_pak(root, pak, out),
    )
}

/// Collect the base game's audio: `Data/` plus
/// `Localization/` (the ~300k voiceover oggs a Data-only
/// source missed), and nothing else — a game root also
/// holds `Mods/`, whose audio is not base game. Voiceover
/// rows carry the `Localization/` inner prefix. Missing
/// subfolders count as skipped sources, like any other
/// nonexistent root. Case-variant folder names count.
#[must_use]
pub fn collect_audio_game(game_dir: &Path) -> (Vec<CollectedAudio>, usize) {
    let mut out = Vec::new();
    let mut skipped = 0usize;
    for name in ["Data", "Localization"] {
        let dirs = crate::paths::child_dirs_ci(game_dir, name);
        if dirs.is_empty() {
            skipped += 1;
            continue;
        }
        for dir in dirs {
            let (mut entries, dir_skipped) = collect_audio(&dir);
            skipped += dir_skipped;
            if name == "Localization" {
                for entry in &mut entries {
                    entry.localization = true;
                    if strip_prefix_ci(&entry.inner, "Localization/").is_none() {
                        entry.inner = format!("Localization/{}", entry.inner);
                    }
                }
            }
            out.extend(entries);
        }
    }
    // Same order collect_kind gives one root: source, then
    // inner, case-insensitive. One sort over ~300k rows is
    // milliseconds; the list itself is virtualized and the
    // search filter is cached per search text.
    out.sort_by(|a, b| {
        crate::util::cmp_ignore_ascii_case(&a.source, &b.source)
            .then_with(|| crate::util::cmp_ignore_ascii_case(&a.inner, &b.inner))
    });
    (out, skipped)
}

fn collect_audio_from_pak(root: &Path, pak: &Path, out: &mut Vec<CollectedAudio>) -> usize {
    let source = crate::util::os_string(pak.file_name());
    // A pak under <root>/Localization/ (any casing), in a
    // root that is the Localization folder, or opened
    // directly from one is voiceover: rows get the
    // Localization/ prefix so display and clone routing
    // stay truthful (entry names inside stay bare). An
    // ancestor merely named Localization higher up (an
    // install under ~/Localization/KCD2) does not count.
    let localization = pak
        .strip_prefix(root)
        .ok()
        .and_then(|rel| rel.components().next())
        .is_some_and(|first| {
            first
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case("Localization")
        })
        || root
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("Localization"))
        || (root == pak
            && pak
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|n| n.eq_ignore_ascii_case("Localization")));
    let Ok(index) = crate::pak::entry_index(pak) else {
        return 1;
    };
    for (inner, size) in index {
        if is_listed_audio(&inner) {
            // Prefix unconditionally: an authored
            // `Localization/…` entry inside a voiceover pak
            // keeps its full name under our prefix, so
            // pak_entry_inner strips exactly one level and
            // the read stays byte-exact.
            let inner = if localization {
                format!("Localization/{inner}")
            } else {
                inner
            };
            out.push(CollectedAudio {
                inner,
                source: source.clone(),
                pak: Some(pak.to_path_buf()),
                loose: None,
                size,
                localization,
                held: None,
            });
        }
    }
    0
}

/// Read one collected file's bytes (loose read, or the single
/// pak entry) for playing/cloning. Missing entries are an
/// error, never a silent empty file.
pub fn read_audio(file: &CollectedAudio) -> Result<Vec<u8>> {
    if let Some(held) = &file.held
        && file.loose.as_ref().is_none_or(|path| !path.is_file())
        && file.pak.as_ref().is_none_or(|path| !path.is_file())
    {
        return Ok(held.to_vec());
    }
    if file.loose.is_none() && file.pak.is_none() {
        return Err(Error::msg(format!("no source for {}", file.inner)));
    }
    crate::pak::read_collected_bytes(
        file.loose.as_deref(),
        file.pak.as_deref(),
        file.pak_entry_inner(),
    )?
    .ok_or_else(|| {
        Error::msg(format!(
            "{} not readable in {} (missing or over the size cap)",
            file.inner, file.source
        ))
    })
}

#[cfg(test)]
mod tests;
