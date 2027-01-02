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
/// Length bounds for the Audio list. `None` bound = open
/// on that side; both `None` = inactive (everything
/// shows, no probing is triggered). Unknown duration —
/// not probed yet, `.bank`, or a header that would not
/// parse — is an explicit choice, never silent:
/// `include_unknown` shows those rows, clearing it hides
/// them. Bounds are inclusive; `min > max` matches no
/// known length (the GUI says so instead of swapping).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioLengthFilter {
    pub min: Option<std::time::Duration>,
    pub max: Option<std::time::Duration>,
    pub include_unknown: bool,
}

impl Default for AudioLengthFilter {
    fn default() -> Self {
        Self {
            min: None,
            max: None,
            include_unknown: true,
        }
    }
}

impl AudioLengthFilter {
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.min.is_some() || self.max.is_some()
    }

    #[must_use]
    pub fn matches(&self, duration: Option<std::time::Duration>) -> bool {
        if !self.is_active() {
            return true;
        }
        match duration {
            Some(duration) => {
                self.min.is_none_or(|min| duration >= min)
                    && self.max.is_none_or(|max| duration <= max)
            }
            None => self.include_unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioFilter {
    pub language: Option<Language>,
    pub source: AudioSourceFilter,
    pub length: AudioLengthFilter,
}

impl AudioFilter {
    /// `duration` is the probed length when known; `None`
    /// is unknown (unprobed, `.bank`, unparseable) and the
    /// length filter's explicit unknown choice decides.
    #[must_use]
    pub fn matches(
        &self,
        entry: &CollectedAudio,
        search: &str,
        duration: Option<std::time::Duration>,
    ) -> bool {
        if !self.length.matches(duration) {
            return false;
        }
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

/// One Ogg page found by walking the container (pages are
/// contiguous; walking avoids false `OggS` inside audio
/// data). Shared by duration probing here and the GUI
/// player's seek slicing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OggPage {
    pub offset: usize,
    /// Sample position at the end of the last packet that
    /// completes in this page; -1 when none does.
    pub granule: i64,
    pub header_type: u8,
}

#[must_use]
pub fn ogg_pages(bytes: &[u8]) -> Vec<OggPage> {
    let mut pages = Vec::new();
    let mut offset = 0usize;
    while offset + 27 <= bytes.len() && &bytes[offset..offset + 4] == b"OggS" {
        let segments = usize::from(bytes[offset + 26]);
        let table_end = offset + 27 + segments;
        if table_end > bytes.len() {
            break;
        }
        let payload: usize = bytes[offset + 27..table_end]
            .iter()
            .map(|&n| usize::from(n))
            .sum();
        let len = 27 + segments + payload;
        if offset + len > bytes.len() {
            break;
        }
        let granule = i64::from_le_bytes(
            bytes[offset + 6..offset + 14]
                .try_into()
                .expect("granule slice is 8 bytes"),
        );
        pages.push(OggPage {
            offset,
            granule,
            header_type: bytes[offset + 5],
        });
        offset += len;
    }
    pages
}

/// Vorbis sample rate from the identification header
/// (`\x01vorbis`, version, channels, rate).
#[must_use]
pub fn ogg_sample_rate(bytes: &[u8]) -> Option<u32> {
    let at = bytes.windows(7).position(|w| w == b"\x01vorbis")?;
    let rate = u32::from_le_bytes(bytes.get(at + 12..at + 16)?.try_into().ok()?);
    (rate > 0).then_some(rate)
}

/// Ogg track length from the container: the largest page
/// granule is the total sample count (the Vorbis decoder
/// reports no duration).
#[must_use]
pub fn ogg_duration(bytes: &[u8]) -> Option<std::time::Duration> {
    let rate = ogg_sample_rate(bytes)?;
    let frames = ogg_pages(bytes)
        .iter()
        .map(|page| page.granule)
        .filter(|&granule| granule > 0)
        .max()?;
    Some(std::time::Duration::from_secs_f64(
        frames as f64 / f64::from(rate),
    ))
}

/// WAV length from the RIFF header: `data` chunk size /
/// `fmt ` byte rate. `bytes` may be a prefix — the
/// declared data size is capped by `total_size` so a
/// truncated file reports what is actually there. RF64
/// (`ds64`) is not read: unknown, not a wrong number.
#[must_use]
pub fn wav_duration(bytes: &[u8], total_size: u64) -> Option<std::time::Duration> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut byte_rate: Option<u32> = None;
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u64::from(u32::from_le_bytes(
            bytes[offset + 4..offset + 8].try_into().ok()?,
        ));
        let body = offset + 8;
        match id {
            b"fmt " => {
                // audio_format, channels, sample_rate,
                // byte_rate, block_align, bits_per_sample
                let rate = u32::from_le_bytes(bytes.get(body + 8..body + 12)?.try_into().ok()?);
                if rate == 0 {
                    return None;
                }
                byte_rate = Some(rate);
            }
            b"data" => {
                let rate = u64::from(byte_rate?);
                let present = total_size.saturating_sub(body as u64);
                let data = size.min(present);
                return Some(std::time::Duration::from_secs_f64(
                    data as f64 / rate as f64,
                ));
            }
            _ => {}
        }
        // Chunks are word-aligned: odd sizes carry a pad.
        let advance = 8 + size + (size & 1);
        offset = offset.checked_add(usize::try_from(advance).ok()?)?;
    }
    None
}

/// Duration from whole-file bytes, by extension. `.bank`
/// and anything else: unknown (`None`).
#[must_use]
pub fn audio_duration_from_bytes(inner: &str, bytes: &[u8]) -> Option<std::time::Duration> {
    if crate::util::ends_with_ignore_case(inner, ".ogg") {
        ogg_duration(bytes)
    } else if crate::util::ends_with_ignore_case(inner, ".wav") {
        wav_duration(bytes, bytes.len() as u64)
    } else {
        None
    }
}

/// Probe durations for `(index, entry)` rows, emitting
/// `(index, duration)` batches through `on_batch` as they
/// land. Pak rows are grouped by pak and read in bounded
/// chunks (one pak open per chunk, never per entry — the
/// per-entry open re-parses the central directory, which
/// over 300k voiceover rows is the whole cost). Loose
/// files read head+tail only. Unreadable/unparseable rows
/// emit `None` (unknown) instead of vanishing, and
/// `cancelled` is checked between chunks so a stale probe
/// stops instead of competing with its replacement.
pub fn probe_audio_durations(
    rows: &[(usize, CollectedAudio)],
    cancelled: &dyn Fn() -> bool,
    on_batch: &mut dyn FnMut(Vec<(usize, Option<std::time::Duration>)>),
) {
    const MAX_CHUNK_ROWS: usize = 512;
    const MAX_CHUNK_BYTES: u64 = 32 * 1024 * 1024;
    let mut pak_rows: crate::util::FastMap<PathBuf, Vec<&(usize, CollectedAudio)>> =
        Default::default();
    let mut loose_batch: Vec<(usize, Option<std::time::Duration>)> = Vec::new();
    for row in rows {
        if cancelled() {
            return;
        }
        if let (Some(pak), None) = (&row.1.pak, &row.1.held) {
            pak_rows.entry(pak.clone()).or_default().push(row);
        } else {
            loose_batch.push((row.0, probe_loose_duration(&row.1)));
            if loose_batch.len() >= MAX_CHUNK_ROWS {
                on_batch(std::mem::take(&mut loose_batch));
            }
        }
    }
    if !loose_batch.is_empty() {
        on_batch(loose_batch);
    }
    // Deterministic pak order (batch landing order is
    // visible in progress counts; hash order is not).
    let mut pak_groups: Vec<_> = pak_rows.into_iter().collect();
    pak_groups.sort_by(|a, b| a.0.cmp(&b.0));
    for (pak, group) in pak_groups {
        let mut chunk: Vec<&(usize, CollectedAudio)> = Vec::new();
        let mut chunk_bytes = 0u64;
        for row in group {
            if !chunk.is_empty()
                && (chunk.len() >= MAX_CHUNK_ROWS
                    || chunk_bytes.saturating_add(row.1.size) > MAX_CHUNK_BYTES)
            {
                probe_pak_chunk(&pak, &chunk, on_batch);
                chunk.clear();
                chunk_bytes = 0;
                if cancelled() {
                    return;
                }
            }
            chunk_bytes = chunk_bytes.saturating_add(row.1.size);
            chunk.push(row);
        }
        if !chunk.is_empty() {
            if cancelled() {
                return;
            }
            probe_pak_chunk(&pak, &chunk, on_batch);
        }
    }
}

fn probe_pak_chunk(
    pak: &Path,
    chunk: &[&(usize, CollectedAudio)],
    on_batch: &mut dyn FnMut(Vec<(usize, Option<std::time::Duration>)>),
) {
    let wanted: crate::util::FastSet<&str> =
        chunk.iter().map(|row| row.1.pak_entry_inner()).collect();
    let read =
        crate::pak::read_entries_filtered_partial(pak, |name| wanted.contains(name), |_| None);
    let mut by_inner: crate::util::FastMap<String, Option<std::time::Duration>> =
        Default::default();
    if let Ok((entries, _failures)) = read {
        for entry in entries {
            let duration = audio_duration_from_bytes(&entry.name, &entry.data);
            by_inner.insert(entry.name, duration);
        }
    }
    on_batch(
        chunk
            .iter()
            .map(|row| {
                (
                    row.0,
                    by_inner.get(row.1.pak_entry_inner()).copied().flatten(),
                )
            })
            .collect(),
    );
}

/// Loose/held duration without reading a whole music file:
/// held bytes parse directly; loose `.wav` needs only the
/// header; loose `.ogg` needs the sample rate (head) and
/// the last page granule (tail, page structure validated
/// against EOF so `OggS` bytes inside audio data cannot
/// fake a length).
fn probe_loose_duration(entry: &CollectedAudio) -> Option<std::time::Duration> {
    if let Some(held) = &entry.held {
        return audio_duration_from_bytes(&entry.inner, held);
    }
    let path = entry.loose.as_deref()?;
    use std::io::{Read as _, Seek as _, SeekFrom};
    const HEAD: u64 = 64 * 1024;
    let total = std::fs::metadata(path).ok()?.len();
    if total <= HEAD * 2 {
        let bytes = std::fs::read(path).ok()?;
        return audio_duration_from_bytes(&entry.inner, &bytes);
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut head = vec![0u8; HEAD as usize];
    file.read_exact(&mut head).ok()?;
    if crate::util::ends_with_ignore_case(&entry.inner, ".wav") {
        return wav_duration(&head, total);
    }
    if !crate::util::ends_with_ignore_case(&entry.inner, ".ogg") {
        return None;
    }
    let rate = ogg_sample_rate(&head)?;
    let mut tail = vec![0u8; HEAD as usize];
    file.seek(SeekFrom::Start(total - HEAD)).ok()?;
    file.read_exact(&mut tail).ok()?;
    let mut frames: Option<i64> = None;
    let mut at = 0usize;
    while at + 27 <= tail.len() {
        if &tail[at..at + 4] != b"OggS" {
            at += 1;
            continue;
        }
        let segments = usize::from(tail[at + 26]);
        let table_end = at + 27 + segments;
        if table_end > tail.len() {
            break;
        }
        let payload: usize = tail[at + 27..table_end]
            .iter()
            .map(|&n| usize::from(n))
            .sum();
        let end = table_end + payload;
        // A real page ends at EOF or where the next page
        // starts; anything else is audio data spelling OggS.
        if end == tail.len() || tail.get(end..end + 4) == Some(b"OggS".as_slice()) {
            let granule = i64::from_le_bytes(tail[at + 6..at + 14].try_into().expect("8 bytes"));
            if granule > 0 {
                frames = Some(frames.map_or(granule, |best: i64| best.max(granule)));
            }
            at = end.max(at + 4);
        } else {
            at += 4;
        }
    }
    Some(std::time::Duration::from_secs_f64(
        frames? as f64 / f64::from(rate),
    ))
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
