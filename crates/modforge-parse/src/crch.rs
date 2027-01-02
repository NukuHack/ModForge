//! CryEngine chunked files (`CrCh`): the shared chunk-table
//! parser for the model/animation family — `.cgf`, `.cga`,
//! `.chr`, `.skin` and their companions
//! (`.cgfm`/`.cgam`/`.skina`/`.skinm`), plus `.caf`/`.dba`/
//! `.anm` animation and `.img` blend data (both observed
//! `CrChF` v7 on real files, 2027-01-02). `.cax` is NOT in
//! this family: real `GeomCaches.pak` files start
//! `CAXCACHE`, a geometry cache — see [`geom_cache_note`].
//! The family all starts the same way (observed on real
//! files, 2027-01-01): `CrCh` magic, a version word
//! whose little-endian bytes read `46 07 00 00` — `F` then
//! 7, i.e. version `0x746` — a chunk count, and the chunk
//! table offset (`0x10`, right after the 16-byte header).
//! Each 16-byte table entry is chunk type (i16), chunk
//! version (i16), id (i32), payload size (i32) and payload
//! offset (i32).
//!
//! This module owns that table shape for every consumer:
//! the `.skin` hiding-group parser (strict, payloads
//! copied), model export/compile (forgiving payload
//! slices), the Files metadata preview and `--validate`
//! table-bounds checks (forgiving, problems named). Chunk
//! payloads themselves are not decoded here — no geometry,
//! no animation curves; that stays with the external
//! converter / `rc.exe` pipeline (ROADMAP).
//!
//! Defensive by construction: every read is
//! bounds-checked, arithmetic is widened/checked, chunk
//! counts are capped, and corrupt shapes come back as
//! named `problems`, never a panic or a huge allocation.

/// File magic, bytes 0..4.
pub const CRCH_MAGIC: &[u8; 4] = b"CrCh";
/// Known version word at bytes 4..8 (`46 07 00 00` LE).
/// Other versions are reported, not rejected: unknown is
/// not proven broken (the `.skin` parser stays strict).
pub const CRCH_VERSION: i32 = 0x746;
/// Header size; the chunk table normally starts here.
pub const CRCH_HEADER_BYTES: usize = 16;
/// One chunk-table entry.
pub const CRCH_ENTRY_BYTES: usize = 16;
/// Prefix that covers the header plus a generous chunk
/// table (524288 entries, 8 MiB): preview/validate read
/// at most this much of a large model, never the whole
/// geometry. Sized for real blend data — the base game's
/// `FacialAnimations.img` carries 295556 chunks (a
/// 4.7 MiB table, observed 2027-01-02), so a chunk-count
/// cap would flag a legitimate file; sanity is judged by
/// the table fitting the file, not by an arbitrary count.
pub const CRCH_TABLE_BYTES: u64 = (CRCH_HEADER_BYTES + 524_288 * CRCH_ENTRY_BYTES) as u64;
/// Chunk rows retained in [`CrchMeta`] for preview. Bounds
/// are checked over every row read; only the first this
/// many are kept, so a 295k-chunk table does not pin its
/// whole row list in the detail state.
pub const CRCH_STORED_ROWS: usize = 8192;
/// CryTek animation-variant magic, bytes 0..8
/// (`CryTek` + two NULs), observed on a real `.anm`
/// whose siblings are `CrCh`: embedded NUL-terminated
/// source path / export date / author strings follow.
pub const CRYTEK_MAGIC: &[u8; 8] = b"CryTek\0\0";

/// Extensions of the chunked model/animation family.
const CRCH_EXTENSIONS: [&str; 12] = [
    "cgf", "cga", "chr", "skin", "cgfm", "cgam", "skina", "skinm", "caf", "dba", "anm", "img",
];

/// Geometry-cache magic (`.cax`, `GeomCaches.pak`).
pub const CAXCACHE_MAGIC: &[u8; 8] = b"CAXCACHE";

/// Honest preview note for a `.cax` geometry cache:
/// recognized by magic, not decoded, and explicitly not
/// a `CrCh` chunk file (so validate never flags it
/// `invalid-chunk-table`). `None` for non-`.cax` names.
#[must_use]
pub fn geom_cache_note(name: &str, bytes: &[u8]) -> Option<String> {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    if !file
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("cax"))
    {
        return None;
    }
    if bytes.starts_with(CAXCACHE_MAGIC) {
        Some(
            "Geometry cache (CAXCACHE) — recognized, not decoded;              not a CrCh chunk file. Hex in the raw section."
                .to_owned(),
        )
    } else {
        Some(
            "Geometry cache (.cax) — not decoded, and not a CrCh              chunk file (no CAXCACHE magic in the bytes read).              Hex in the raw section."
                .to_owned(),
        )
    }
}

/// Is this inner path one of the `CrCh` families (by
/// extension, case-insensitive)?
#[must_use]
pub fn is_crch_file(inner: &str) -> bool {
    let file = inner.rsplit(['/', '\\']).next().unwrap_or(inner);
    file.rsplit_once('.').is_some_and(|(_, ext)| {
        CRCH_EXTENSIONS
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

/// One chunk-table entry, fields as stored (signed: a
/// negative size/offset is a corrupt shape to name, not
/// a value to wrap).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrchChunk {
    pub chunk_type: i16,
    pub version: i16,
    pub id: i32,
    pub size: i32,
    pub offset: i32,
}

impl CrchChunk {
    /// Payload slice when the entry is in bounds for
    /// `data` (the whole file, not a prefix).
    #[must_use]
    pub fn payload<'a>(&self, data: &'a [u8]) -> Option<&'a [u8]> {
        let start = usize::try_from(self.offset).ok()?;
        let end = start.checked_add(usize::try_from(self.size).ok()?)?;
        data.get(start..end)
    }

    /// Known chunk-type name, where this codebase already
    /// relies on the meaning. Everything else stays a hex
    /// type in previews — no invented names.
    #[must_use]
    pub const fn type_name(&self) -> Option<&'static str> {
        match self.chunk_type {
            0x1000 => Some("mesh"),
            0x1012 => Some("material name"),
            0x1016 => Some("vertex colors"),
            _ => None,
        }
    }
}

/// A parsed chunk table (header fields + entries whose
/// table rows were readable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrchTable {
    pub version: i32,
    pub table_offset: i32,
    pub chunks: Vec<CrchChunk>,
}

fn i16le(bytes: &[u8], at: usize) -> Option<i16> {
    bytes
        .get(at..at + 2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
}

fn i32le(bytes: &[u8], at: usize) -> Option<i32> {
    bytes
        .get(at..at + 4)
        .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Strict table parse over the whole file: magic, sane
/// count/table offset, every table row and every payload
/// in bounds. `None` = not provably this shape. Version
/// is not gated here (`.skin` gates its own); duplicate
/// ids / overlapping payloads are the caller's rule
/// (export tolerates, skin/compile reject).
#[must_use]
pub fn parse_crch_table(data: &[u8]) -> Option<CrchTable> {
    if data.len() < CRCH_HEADER_BYTES || &data[..4] != CRCH_MAGIC {
        return None;
    }
    let version = i32le(data, 4)?;
    let count = i32le(data, 8)?;
    let table_offset = i32le(data, 12)?;
    // No count cap: the table fitting the data (checked
    // below) is the sanity bound, and it also bounds the
    // allocation to the input size.
    if count < 0 || table_offset < 0 {
        return None;
    }
    let table_start = usize::try_from(table_offset).ok()?;
    let table_end = table_start.checked_add((count as usize).checked_mul(CRCH_ENTRY_BYTES)?)?;
    if table_end > data.len() {
        return None;
    }
    let mut chunks = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        let at = table_start + i * CRCH_ENTRY_BYTES;
        let chunk = CrchChunk {
            chunk_type: i16le(data, at)?,
            version: i16le(data, at + 2)?,
            id: i32le(data, at + 4)?,
            size: i32le(data, at + 8)?,
            offset: i32le(data, at + 12)?,
        };
        chunk.payload(data)?;
        chunks.push(chunk);
    }
    Some(CrchTable {
        version,
        table_offset,
        chunks,
    })
}

/// Forgiving metadata for the Files preview and
/// `--validate`: display lines, the readable chunk rows,
/// and named structural problems (empty = table bounds
/// are consistent). `bytes` may be a prefix of the file;
/// `total_size` is the real size, so bounds are judged
/// against the file, and a table that merely runs past
/// the prefix is noted, not flagged.
/// Which family variant the magic proved. Extension
/// only nominates the family; a `CryTek` file under a
/// `.cgf` name would still be the CryTek variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrchVariant {
    /// `CrCh` chunk table.
    ChunkTable,
    /// `CryTek\0\0` animation variant: recognized, not
    /// decoded, embedded strings previewed in `lines`.
    CryTek,
    /// Neither magic (or too short to tell): problems say
    /// what was found.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrchMeta {
    pub variant: CrchVariant,
    pub version: Option<i32>,
    pub chunk_count: Option<i32>,
    pub table_offset: Option<i32>,
    pub chunks: Vec<CrchChunk>,
    pub lines: Vec<String>,
    pub problems: Vec<String>,
}

/// Metadata for a `CrCh`-family name; `None` when the
/// name is not in the family. A family name with a broken
/// header is `Some` with problems, never `None` (the
/// movie-metadata contract).
#[must_use]
pub fn crch_metadata(name: &str, bytes: &[u8], total_size: u64) -> Option<CrchMeta> {
    if !is_crch_file(name) {
        return None;
    }
    let mut meta = CrchMeta {
        variant: CrchVariant::Unknown,
        version: None,
        chunk_count: None,
        table_offset: None,
        chunks: Vec::new(),
        lines: Vec::new(),
        problems: Vec::new(),
    };
    if bytes.starts_with(CRYTEK_MAGIC) {
        meta.variant = CrchVariant::CryTek;
        meta.lines.push(
            "CryTek animation variant — recognized, not decoded; \
             not a CrCh chunk table. Hex in the raw section."
                .to_owned(),
        );
        meta.lines.extend(crytek_embedded_lines(bytes));
        return Some(meta);
    }
    if bytes.len() < CRCH_HEADER_BYTES {
        meta.problems.push(format!(
            "truncated header: {total_size} byte(s), a CrCh header is {CRCH_HEADER_BYTES}"
        ));
        return Some(meta);
    }
    if &bytes[..4] != CRCH_MAGIC {
        let signature: String = bytes[..4]
            .iter()
            .map(|b| {
                if b.is_ascii_graphic() {
                    *b as char
                } else {
                    '.'
                }
            })
            .collect();
        meta.problems
            .push(format!("not CrCh magic (starts {signature:?})"));
        return Some(meta);
    }
    meta.variant = CrchVariant::ChunkTable;
    let version = i32le(bytes, 4).unwrap_or(0);
    let count = i32le(bytes, 8).unwrap_or(0);
    let table_offset = i32le(bytes, 12).unwrap_or(0);
    meta.version = Some(version);
    meta.chunk_count = Some(count);
    meta.table_offset = Some(table_offset);
    meta.lines.push(format!(
        "version {version:#x}{}, {count} chunk(s), table at {table_offset:#x}, file {}",
        if version == CRCH_VERSION {
            " (known)"
        } else {
            " (not the known 0x746)"
        },
        crate::util::human_bytes(total_size),
    ));
    if count < 0 {
        meta.problems
            .push(format!("chunk count {count} is negative"));
        return Some(meta);
    }
    if count == 0 {
        meta.problems.push("chunk table is empty".to_owned());
        return Some(meta);
    }
    if table_offset < 0 {
        meta.problems
            .push(format!("chunk table offset {table_offset} is negative"));
        return Some(meta);
    }
    let table_start = table_offset as u64;
    let table_end = table_start + count as u64 * CRCH_ENTRY_BYTES as u64;
    if table_start < CRCH_HEADER_BYTES as u64 {
        meta.problems.push(format!(
            "chunk table at {table_offset:#x} overlaps the {CRCH_HEADER_BYTES}-byte header"
        ));
    }
    if table_end > total_size {
        meta.problems.push(format!(
            "chunk table ({count} entries at {table_offset:#x}, ends {table_end:#x}) \
             runs past the {total_size}-byte file"
        ));
        return Some(meta);
    }
    // Rows actually readable in the prefix: the whole
    // table when it was read, else its first rows (a
    // 295k-chunk table past the prefix still previews its
    // head and bounds-checks what was read; the unread
    // tail is noted, not flagged — unknown is not proven
    // broken).
    let readable = if table_end <= bytes.len() as u64 {
        count as usize
    } else {
        (bytes.len() as u64).saturating_sub(table_start) as usize / CRCH_ENTRY_BYTES
    };
    let start = table_start as usize;
    let mut rows: Vec<CrchChunk> = Vec::with_capacity(readable.min(CRCH_STORED_ROWS * 2));
    for i in 0..readable {
        let at = start + i * CRCH_ENTRY_BYTES;
        // In bounds by the readable computation above; the
        // fallible reads keep that proof local.
        let (Some(chunk_type), Some(chunk_version), Some(id), Some(size), Some(offset)) = (
            i16le(bytes, at),
            i16le(bytes, at + 2),
            i32le(bytes, at + 4),
            i32le(bytes, at + 8),
            i32le(bytes, at + 12),
        ) else {
            meta.problems
                .push(format!("chunk table row {i} is truncated"));
            break;
        };
        rows.push(CrchChunk {
            chunk_type,
            version: chunk_version,
            id,
            size,
            offset,
        });
    }
    check_chunk_bounds(&mut meta, &rows, table_end, total_size);
    let payload: u64 = rows
        .iter()
        .filter_map(|chunk| u64::try_from(chunk.size).ok())
        .sum();
    if readable < count as usize {
        meta.lines.push(format!(
            "first {} of {count} chunk row(s) read (table runs past the {} read), {} of payload in those rows",
            rows.len(),
            crate::util::human_bytes(bytes.len() as u64),
            crate::util::human_bytes(payload)
        ));
    } else {
        meta.lines.push(format!(
            "{} chunk row(s) read, {} of payload",
            rows.len(),
            crate::util::human_bytes(payload)
        ));
    }
    rows.truncate(CRCH_STORED_ROWS);
    meta.chunks = rows;
    Some(meta)
}

/// Embedded strings of the CryTek variant, as labelled
/// preview lines: the source `.max` path, export date
/// and author the exporter stamped in (observed shape:
/// NUL-terminated printable runs after a short binary
/// header). Bounded and sanitized — at most the first
/// 64 KiB scanned, runs of 4..=256 printable ASCII, at
/// most 8 lines, control characters never reach the UI.
/// Unlabelled runs are shown as embedded strings rather
/// than guessed at.
fn crytek_embedded_lines(bytes: &[u8]) -> Vec<String> {
    const SCAN_BYTES: usize = 64 * 1024;
    const MAX_LINES: usize = 8;
    let scan = &bytes[..bytes.len().min(SCAN_BYTES)];
    let mut lines = Vec::new();
    let mut run: Vec<u8> = Vec::new();
    let flush = |run: &mut Vec<u8>, lines: &mut Vec<String>| {
        if (4..=256).contains(&run.len()) && lines.len() < MAX_LINES {
            // Printable ASCII by construction of the scan.
            let text = String::from_utf8_lossy(run).into_owned();
            let label = if text.contains('@') {
                "author"
            } else if (text.contains('\\') || text.contains('/'))
                && text.rsplit('.').next().is_some_and(|ext| {
                    ["max", "ma", "mb", "fbx", "dae"]
                        .iter()
                        .any(|known| ext.eq_ignore_ascii_case(known))
                })
            {
                "source"
            } else if [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ]
            .iter()
            .any(|month| text.contains(month))
                && text.chars().filter(char::is_ascii_digit).count() >= 4
            {
                "exported"
            } else {
                "embedded"
            };
            lines.push(format!("{label}: {text}"));
        }
        run.clear();
    };
    for &byte in scan.iter().skip(CRYTEK_MAGIC.len()) {
        if (0x20..=0x7e).contains(&byte) {
            run.push(byte);
            if run.len() > 256 {
                // Over-long run: not a stamped string, drop
                // it whole instead of showing a slice.
                run.clear();
            }
        } else {
            flush(&mut run, &mut lines);
        }
    }
    flush(&mut run, &mut lines);
    lines
}

/// Per-chunk bounds: negative size/offset, payload past
/// EOF, payload overlapping the header/table, duplicate
/// ids, overlapping payloads. Problems are capped with a
/// remainder count so a corrupt table cannot flood the
/// preview/report.
fn check_chunk_bounds(meta: &mut CrchMeta, chunks: &[CrchChunk], table_end: u64, total_size: u64) {
    const MAX_PROBLEMS: usize = 20;
    let mut extra = 0usize;
    let mut push = |meta: &mut CrchMeta, problem: String| {
        if meta.problems.len() < MAX_PROBLEMS {
            meta.problems.push(problem);
        } else {
            extra += 1;
        }
    };
    let mut ids = crate::util::FastSet::default();
    let mut ranges: Vec<(u64, u64, i32)> = Vec::with_capacity(chunks.len());
    for chunk in chunks {
        if !ids.insert(chunk.id) {
            push(meta, format!("duplicate chunk id {}", chunk.id));
        }
        if chunk.size < 0 || chunk.offset < 0 {
            push(
                meta,
                format!(
                    "chunk id {} has negative size/offset ({} at {})",
                    chunk.id, chunk.size, chunk.offset
                ),
            );
            continue;
        }
        let (start, end) = (chunk.offset as u64, chunk.offset as u64 + chunk.size as u64);
        if end > total_size {
            push(
                meta,
                format!(
                    "chunk id {} payload {start:#x}..{end:#x} runs past the {total_size}-byte file",
                    chunk.id
                ),
            );
        }
        if chunk.size > 0 && start < table_end {
            push(
                meta,
                format!(
                    "chunk id {} payload at {start:#x} overlaps the header/chunk table (ends {table_end:#x})",
                    chunk.id
                ),
            );
        }
        if chunk.size > 0 {
            ranges.push((start, end, chunk.id));
        }
    }
    ranges.sort_unstable();
    for pair in ranges.windows(2) {
        if pair[1].0 < pair[0].1 {
            push(
                meta,
                format!(
                    "chunk id {} payload overlaps chunk id {}",
                    pair[1].2, pair[0].2
                ),
            );
        }
    }
    if extra > 0 {
        meta.problems
            .push(format!("and {extra} more chunk-table problem(s)"));
    }
}

#[cfg(test)]
mod tests;
