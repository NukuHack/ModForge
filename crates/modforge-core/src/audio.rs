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
        if self.localization
            || strip_prefix_ci(&self.inner, "Localization/").is_some()
            || strip_prefix_ci(&self.inner, "Data/").is_some()
        {
            self.inner.clone()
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
        strip_prefix_ci(&self.inner, "Data/")
            .unwrap_or(&self.inner)
            .to_owned()
    }
}

/// Case-insensitive `prefix` strip (prefix is ASCII with a
/// trailing `/`); the remainder keeps its original casing.
fn strip_prefix_ci<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    (path.len() > prefix.len()
        && path.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes()))
    .then(|| &path[prefix.len()..])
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
            let localization = strip_prefix_ci(&inner, "Localization/").is_some();
            std::fs::metadata(path).ok().map(|meta| CollectedAudio {
                inner,
                source: String::new(),
                pak: None,
                loose: Some(path.to_path_buf()),
                size: meta.len(),
                localization,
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
    let source = pak
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    // A pak under <root>/Localization/ is voiceover: rows
    // get the Localization/ prefix so display and clone
    // routing stay truthful (entry names inside stay bare).
    let localization = pak
        .strip_prefix(root)
        .ok()
        .and_then(|rel| rel.components().next())
        .is_some_and(|first| {
            first
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case("Localization")
        });
    let Ok(index) = crate::pak::entry_index(pak) else {
        return 1;
    };
    for (inner, size) in index {
        if is_listed_audio(&inner) {
            let inner = if localization && strip_prefix_ci(&inner, "Localization/").is_none() {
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
            });
        }
    }
    0
}

/// Read one collected file's bytes (loose read, or the single
/// pak entry) for playing/cloning. Missing entries are an
/// error, never a silent empty file.
pub fn read_audio(file: &CollectedAudio) -> Result<Vec<u8>> {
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
