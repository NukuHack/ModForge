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

impl CollectedAudio {
    /// `source:inner`, or just `inner` for loose files.
    #[must_use]
    pub fn location(&self) -> String {
        if self.source.is_empty() {
            self.inner.clone()
        } else {
            format!("{}:{}", self.source, self.inner)
        }
    }

    /// Extension without the dot, as written ("" when none).
    #[must_use]
    pub fn extension(&self) -> &str {
        let file = self.inner.rsplit('/').next().unwrap_or(&self.inner);
        file.rfind('.')
            .filter(|&i| i > 0)
            .map_or("", |i| &file[i + 1..])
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

fn is_audio(name: &str) -> bool {
    crate::util::ends_with_ignore_case(name, ".ogg")
        || crate::util::ends_with_ignore_case(name, ".wav")
}

fn sort_collected(out: &mut [CollectedAudio]) {
    out.sort_by(|a, b| {
        a.source
            .bytes()
            .map(|c| c.to_ascii_lowercase())
            .cmp(b.source.bytes().map(|c| c.to_ascii_lowercase()))
            .then_with(|| {
                a.inner
                    .bytes()
                    .map(|c| c.to_ascii_lowercase())
                    .cmp(b.inner.bytes().map(|c| c.to_ascii_lowercase()))
            })
    });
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
    let mut out = Vec::new();
    let mut skipped = 0usize;
    if root.is_file() {
        if is_audio(&root.to_string_lossy()) {
            if let Ok(meta) = std::fs::metadata(root) {
                out.push(CollectedAudio {
                    inner: root
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                    source: String::new(),
                    pak: None,
                    loose: Some(root.to_path_buf()),
                    size: meta.len(),
                });
            }
        } else {
            skipped += collect_audio_from_pak(root, &mut out);
        }
        if out.is_empty() && skipped == 0 {
            skipped = 1;
        }
        sort_collected(&mut out);
        return (out, skipped);
    }
    let mut files = Vec::new();
    crate::pak::collect_files(root, &mut files);
    files.sort();
    enum Task {
        Pak(PathBuf),
        Loose(PathBuf),
    }
    let mut tasks: Vec<(u64, Task)> = Vec::new();
    for path in files {
        let name = path.to_string_lossy();
        if is_audio(&name) {
            tasks.push((0, Task::Loose(path)));
        } else if crate::util::ends_with_ignore_case(&name, ".pak") {
            let size = std::fs::metadata(&path).map_or(0, |m| m.len());
            tasks.push((size, Task::Pak(path)));
        }
    }
    tasks.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    let root = root.to_path_buf();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(tasks.len().max(1));
    let results: Vec<(Vec<CollectedAudio>, usize)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let slot = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((_, task)) = tasks.get(slot) else {
                            break;
                        };
                        let mut entries = Vec::new();
                        let skipped = match task {
                            Task::Pak(path) => collect_audio_from_pak(path, &mut entries),
                            Task::Loose(path) => {
                                if let Ok(meta) = std::fs::metadata(path) {
                                    entries.push(CollectedAudio {
                                        inner: path
                                            .strip_prefix(&root)
                                            .unwrap_or(path)
                                            .to_string_lossy()
                                            .replace('\\', "/"),
                                        source: String::new(),
                                        pak: None,
                                        loose: Some(path.clone()),
                                        size: meta.len(),
                                    });
                                }
                                0
                            }
                        };
                        mine.push((entries, skipped));
                    }
                    mine
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    for (entries, task_skipped) in results {
        out.extend(entries);
        skipped += task_skipped;
    }
    sort_collected(&mut out);
    (out, skipped)
}

fn collect_audio_from_pak(pak: &Path, out: &mut Vec<CollectedAudio>) -> usize {
    let source = pak
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let Ok(index) = crate::pak::entry_index(pak) else {
        return 1;
    };
    for (inner, size) in index {
        if is_audio(&inner) {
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
    if let Some(path) = &file.loose {
        return Ok(std::fs::read(path)?);
    }
    let Some(pak) = &file.pak else {
        return Err(Error::msg(format!("no source for {}", file.inner)));
    };
    crate::pak::read_entry(pak, &file.inner)?.ok_or_else(|| {
        Error::msg(format!(
            "{} not readable in {} (missing or over the size cap)",
            file.inner, file.source
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_loose_and_pak_audio() {
        let dir = std::env::temp_dir().join(format!("modforge-audio-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Localization/Dialog")).unwrap();
        std::fs::write(dir.join("Localization/Dialog/loose.ogg"), b"OggS-loose").unwrap();
        std::fs::write(dir.join("Localization/Dialog/notes.txt"), b"nope").unwrap();
        crate::pak::write_pak(
            &dir.join("English.pak"),
            &[
                (
                    "Localization/Dialog/packed.ogg".to_owned(),
                    b"OggS-packed".to_vec(),
                ),
                (
                    "Localization/Dialog/music.bank".to_owned(),
                    b"bank".to_vec(),
                ),
                ("Localization/Dialog/tone.WAV".to_owned(), b"RIFF".to_vec()),
            ],
        )
        .unwrap();
        std::fs::write(dir.join("broken.pak"), b"not a zip").unwrap();

        let (entries, skipped) = collect_audio(&dir);
        assert_eq!(skipped, 1, "broken.pak");
        let inners: Vec<&str> = entries.iter().map(|e| e.inner.as_str()).collect();
        assert_eq!(
            inners,
            [
                "Localization/Dialog/loose.ogg",
                "Localization/Dialog/packed.ogg",
                "Localization/Dialog/tone.WAV",
            ]
        );
        let packed = entries.iter().find(|e| e.source == "English.pak").unwrap();
        assert_eq!(packed.size, 11);
        assert_eq!(packed.extension(), "ogg");
        assert_eq!(read_audio(packed).unwrap(), b"OggS-packed");
        let loose = entries.iter().find(|e| e.loose.is_some()).unwrap();
        assert_eq!(read_audio(loose).unwrap(), b"OggS-loose");
        assert!(packed.matches_search("PACKED"));
        assert!(!packed.matches_search("loose"));

        let (one, skipped) = collect_audio(&dir.join("Localization/Dialog/loose.ogg"));
        assert_eq!((one.len(), skipped), (1, 0));
        let (one, skipped) = collect_audio(&dir.join("English.pak"));
        assert_eq!((one.len(), skipped), (2, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
