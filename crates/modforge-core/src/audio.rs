//! Audio page core: collect playable `.ogg`/`.wav` files from
//! a source (game Data, a mod folder, a folder, or a single
//! pak/file) by name + size without decompressing — voiceover
//! paks are gigabytes, so bytes are read on play/clone only.
//! Only what rodio is built to decode (lewton + wav) is
//! listed; `.bank`/`.fsb`/`.mp3` would only produce errors.

use crate::error::{Error, Result};
use std::path::{Path, PathBuf};

/// One audio file found on disk or in a pak, for browsing,
/// playing, and cloning into a mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedAudio {
    /// Path inside its source (`Localization/Dialog/x.ogg`).
    /// Loose files under a mod folder carry a `Data/` prefix;
    /// clone strips it (see the GUI clone path).
    pub inner: String,
    /// Display source: pak file name, or empty for loose files.
    pub source: String,
    /// Pak the entry lives in; `None` for loose files.
    pub pak: Option<PathBuf>,
    /// Loose file on disk; `None` for pak entries.
    pub loose: Option<PathBuf>,
    /// Uncompressed size in bytes.
    pub size: u64,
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

/// Collect every playable audio file under `root`: a single
/// `.ogg`/`.wav` file, a single `.pak`, or a directory tree
/// (loose files plus audio entries inside every `.pak`,
/// recursively — a game `Data/` folder works). Pak entries
/// come from central directories only; paks run in parallel
/// across cores, largest first. Sorted by location. Returns
/// the files plus how many paks were unreadable.
#[must_use]
pub fn collect_audio(root: &Path) -> (Vec<CollectedAudio>, usize) {
    crate::pak::collect_kind(
        root,
        is_playable_audio,
        &|path, inner| {
            std::fs::metadata(path).ok().map(|meta| CollectedAudio {
                inner,
                source: String::new(),
                pak: None,
                loose: Some(path.to_path_buf()),
                size: meta.len(),
            })
        },
        &collect_audio_from_pak,
    )
}

fn collect_audio_from_pak(pak: &Path, out: &mut Vec<CollectedAudio>) -> usize {
    let source = pak
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let Ok(index) = crate::pak::entry_index(pak) else {
        return 1;
    };
    for (inner, size) in index {
        if is_playable_audio(&inner) {
            out.push(CollectedAudio {
                inner,
                source: source.clone(),
                pak: Some(pak.to_path_buf()),
                loose: None,
                size,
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
    crate::pak::read_collected_bytes(file.loose.as_deref(), file.pak.as_deref(), &file.inner)?
        .ok_or_else(|| {
            Error::msg(format!(
                "{} not readable in {} (missing or over the size cap)",
                file.inner, file.source
            ))
        })
}

#[cfg(test)]
mod tests;
