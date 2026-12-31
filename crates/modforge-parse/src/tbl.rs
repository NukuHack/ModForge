//! Read-only inspector for the binary `.tbl` database
//! tables shipped beside the table XML in `Tables.pak`.
//!
//! Format as reverse-engineered 2026-12-31 from the 390
//! vanilla `.tbl`/XML pairs in a real `Tables.pak` (no
//! public format document was found; web sources only
//! describe unrelated `.tbl` formats). Every one of the
//! 390 files fits this layout exactly:
//!
//! ```text
//! offset  size  field
//! 0       u32   format version (3 in every vanilla file)
//! 4       u64   schema hash (196 distinct values over
//!               390 files; tables sharing a row schema
//!               share the hash, derivation unknown)
//! 12      u32   table version (the XML group element's
//!               `version` attribute, 390/390)
//! 16      u32   row count
//! 20      u32   string-blob byte length
//! 24      u32   string count
//! 28      ..    fixed-size rows, row count × row size
//! ..      ..    string blob: NUL-terminated UTF-8
//!               strings, deduplicated, no empty string
//! ```
//!
//! Row layout is schema-defined and NOT in the file:
//! columns are C-struct fields in game-code order
//! (`i32`/`f32`/`bool`-as-`i32`, `u64` byte offset into
//! the string blob, 16-byte Windows-layout GUID), with
//! alignment padding. The shipped `schema0.xsd` gives
//! column names/types but its attribute order does not
//! always match the binary order, and 182 of the 390
//! tables have no schema in the shipped XSDs at all, so
//! this module deliberately does not decode rows or
//! write `.tbl` files — see `docs/ROADMAP.md` for the
//! exact missing evidence. What it proves is structural:
//! header consistency, row size, and the string table.

/// Header size in bytes (see module docs).
pub const TBL_HEADER_BYTES: usize = 28;

/// The only format version seen in vanilla data.
pub const TBL_KNOWN_VERSION: u32 = 3;

/// Structural summary of one binary `.tbl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TblInfo {
    pub version: u32,
    /// Schema hash from the header (derivation unknown;
    /// equal hashes = equal row schema in vanilla data).
    pub schema_hash: u64,
    /// The XML group element's `version` attribute.
    pub table_version: u32,
    pub row_count: u32,
    /// Bytes per row; `None` when there are no rows.
    pub row_size: Option<usize>,
    /// Deduplicated string table, in blob order.
    pub strings: Vec<String>,
    /// Strings appearing more than once in the blob
    /// (vanilla blobs deduplicate; duplicates are noted,
    /// not an error — the game may accept them).
    pub duplicate_strings: usize,
}

/// Why a `.tbl` is not structurally a version-3 table.
/// `UnsupportedVersion` is kept distinct: a future game
/// version's table is unknown, not proven broken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TblError {
    /// 0 bytes: the known startup-crash shape when the
    /// name is vanilla-named (see validate).
    Empty,
    /// Shorter than the 28-byte header.
    TooShort {
        len: usize,
    },
    UnsupportedVersion(u32),
    /// String blob claims more bytes than the file holds.
    StringBlobOverruns {
        claimed: u32,
        available: usize,
    },
    /// Row region does not divide into whole rows (or
    /// rows exist with no bytes / bytes with no rows).
    RowRegionMismatch {
        row_bytes: usize,
        row_count: u32,
    },
    /// Blob does not end with a NUL terminator.
    StringBlobUnterminated,
    /// NUL-separated piece count != header string count.
    StringCountMismatch {
        claimed: u32,
        found: usize,
    },
    /// A blob string is not valid UTF-8.
    StringNotUtf8 {
        offset: usize,
    },
}

impl std::fmt::Display for TblError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "empty file (0 bytes)"),
            Self::TooShort { len } => {
                write!(f, "{len} byte(s), shorter than the 28-byte .tbl header")
            }
            Self::UnsupportedVersion(v) => {
                write!(f, "format version {v} (only version 3 is understood)")
            }
            Self::StringBlobOverruns { claimed, available } => write!(
                f,
                "string blob claims {claimed} byte(s) but only {available} follow the header"
            ),
            Self::RowRegionMismatch {
                row_bytes,
                row_count,
            } => write!(
                f,
                "{row_bytes} row byte(s) do not divide into {row_count} whole row(s)"
            ),
            Self::StringBlobUnterminated => {
                write!(f, "string blob does not end with a NUL terminator")
            }
            Self::StringCountMismatch { claimed, found } => {
                write!(f, "header claims {claimed} string(s), blob holds {found}")
            }
            Self::StringNotUtf8 { offset } => {
                write!(f, "string at blob offset {offset} is not valid UTF-8")
            }
        }
    }
}

impl std::error::Error for TblError {}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    let bytes: [u8; 4] = data
        .get(offset..offset + 4)
        .and_then(|s| s.try_into().ok())
        .unwrap_or([0; 4]);
    u32::from_le_bytes(bytes)
}

/// Inspect one binary `.tbl`. Structural only: rows are
/// not decoded (their layout is schema-defined and not
/// in the file; module docs).
pub fn inspect_tbl(data: &[u8]) -> Result<TblInfo, TblError> {
    if data.is_empty() {
        return Err(TblError::Empty);
    }
    if data.len() < TBL_HEADER_BYTES {
        return Err(TblError::TooShort { len: data.len() });
    }
    let version = u32_at(data, 0);
    if version != TBL_KNOWN_VERSION {
        return Err(TblError::UnsupportedVersion(version));
    }
    let schema_hash = u64::from(u32_at(data, 4)) | (u64::from(u32_at(data, 8)) << 32);
    let table_version = u32_at(data, 12);
    let row_count = u32_at(data, 16);
    let string_bytes = u32_at(data, 20);
    let string_count = u32_at(data, 24);

    let body = &data[TBL_HEADER_BYTES..];
    let blob_len = string_bytes as usize;
    if blob_len > body.len() {
        return Err(TblError::StringBlobOverruns {
            claimed: string_bytes,
            available: body.len(),
        });
    }
    let row_bytes = body.len() - blob_len;
    let row_size = match (row_count, row_bytes) {
        (0, 0) => None,
        (0, _) | (_, 0) => {
            return Err(TblError::RowRegionMismatch {
                row_bytes,
                row_count,
            });
        }
        (rows, bytes) if bytes % rows as usize == 0 => Some(bytes / rows as usize),
        _ => {
            return Err(TblError::RowRegionMismatch {
                row_bytes,
                row_count,
            });
        }
    };

    let blob = &body[row_bytes..];
    let mut strings = Vec::new();
    if !blob.is_empty() {
        if blob.last() != Some(&0) {
            return Err(TblError::StringBlobUnterminated);
        }
        let mut offset = 0usize;
        for piece in blob.split(|b| *b == 0) {
            // The final piece after the trailing NUL is
            // empty by construction, not a string.
            if offset >= blob.len() {
                break;
            }
            let text =
                std::str::from_utf8(piece).map_err(|_| TblError::StringNotUtf8 { offset })?;
            strings.push(text.to_owned());
            offset += piece.len() + 1;
        }
    }
    if strings.len() != string_count as usize {
        return Err(TblError::StringCountMismatch {
            claimed: string_count,
            found: strings.len(),
        });
    }
    let mut sorted = strings.clone();
    sorted.sort();
    sorted.dedup();
    let duplicate_strings = strings.len() - sorted.len();

    Ok(TblInfo {
        version,
        schema_hash,
        table_version,
        row_count,
        row_size,
        strings,
        duplicate_strings,
    })
}

/// The raw fixed-size row region of an inspected table
/// (empty when there are no rows). Callers must not
/// decode columns without the table's schema.
#[must_use]
pub fn tbl_row_region<'a>(data: &'a [u8], info: &TblInfo) -> &'a [u8] {
    let rows = info.row_size.unwrap_or(0) * info.row_count as usize;
    data.get(TBL_HEADER_BYTES..TBL_HEADER_BYTES + rows)
        .unwrap_or(&[])
}

#[cfg(test)]
mod tests;
