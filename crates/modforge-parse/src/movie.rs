//! Read-only header metadata for the two binary movie
//! families in the game data: Scaleform `.gfx` UI movies
//! and Bink 2 `.bk2` video. Header fields only — nothing
//! here decodes a frame, a tag stream or audio. A
//! compressed `.gfx` (`CFX`) inflates at most the first
//! 64 body bytes, enough for the stage rectangle / frame
//! rate / frame count that follow the 8-byte header.
//!
//! Format references: Adobe SWF File Format Specification
//! (the `.gfx` header is the SWF header with `GFX`/`CFX`
//! in place of `FWS`/`CWS`: signature, version byte,
//! little-endian length, bit-packed RECT stage size in
//! twips, 8.8 fixed-point frame rate, frame count) and
//! the MultimediaWiki Bink container description (44-byte
//! little-endian header: `KB2` + revision letter, file
//! size minus 8, frame count, largest frame, width,
//! height, frame-rate dividend/divider, video flags,
//! audio track count, then per-track descriptor arrays).
//!
//! Defensive by construction: every field read is
//! bounds-checked, arithmetic is checked/widened, and
//! corrupt or unknown shapes come back as named
//! `problems`, never a panic and never silence. The
//! truncation/flip tests pin that.

/// Prefix that covers every header field either format
/// can carry (Bink's 256 audio descriptors are the worst
/// case: 44 + 256×12 = 3116 bytes).
pub const MOVIE_HEADER_BYTES: u64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MovieKind {
    Gfx,
    Bk2,
}

/// Header metadata for one `.gfx` / `.bk2` file: display
/// lines for the Files preview plus named problems for
/// `--validate` (empty = header is consistent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieMeta {
    pub kind: MovieKind,
    pub lines: Vec<String>,
    pub problems: Vec<String>,
}

/// Is this inner path one of the movie families (by
/// extension, case-insensitive)?
#[must_use]
pub fn is_movie_file(inner: &str) -> bool {
    crate::util::ends_with_ignore_case(inner, ".gfx")
        || crate::util::ends_with_ignore_case(inner, ".bk2")
}

/// Parse header metadata from a prefix (or the whole
/// file). `total_size` is the real file size, so a
/// declared length can be checked against it even when
/// only a prefix was read. `None` when the name is not a
/// movie file — a movie name with a broken header is
/// `Some` with problems, never `None`.
#[must_use]
pub fn movie_metadata(name: &str, bytes: &[u8], total_size: u64) -> Option<MovieMeta> {
    if crate::util::ends_with_ignore_case(name, ".gfx") {
        Some(gfx_metadata(bytes, total_size))
    } else if crate::util::ends_with_ignore_case(name, ".bk2") {
        Some(bk2_metadata(bytes, total_size))
    } else {
        None
    }
}

fn u16le(bytes: &[u8], offset: usize) -> Option<u16> {
    bytes
        .get(offset..offset + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32le(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn signature(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take(4)
        .map(|b| {
            if b.is_ascii_graphic() {
                *b as char
            } else {
                '.'
            }
        })
        .collect()
}

fn duration_line(frames: u64, fps_num: u64, fps_den: u64) -> Option<String> {
    if frames == 0 || fps_num == 0 || fps_den == 0 {
        return None;
    }
    let seconds = frames as f64 * fps_den as f64 / fps_num as f64;
    Some(format!("duration {seconds:.2} s"))
}

// ── Scaleform GFX ─────────────────────────────────────────────────────────

/// MSB-first bit reader for the SWF RECT.
struct BitReader<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl BitReader<'_> {
    fn read(&mut self, count: usize) -> Option<u32> {
        let mut value: u32 = 0;
        for _ in 0..count {
            let byte = *self.bytes.get(self.bit / 8)?;
            let shift = 7 - (self.bit % 8);
            value = (value << 1) | u32::from((byte >> shift) & 1);
            self.bit += 1;
        }
        Some(value)
    }

    fn read_signed(&mut self, count: usize) -> Option<i32> {
        let raw = self.read(count)?;
        if count == 0 {
            return Some(0);
        }
        let sign = 1u32 << (count - 1);
        Some(if raw & sign != 0 {
            (i64::from(raw) - (1i64 << count)) as i32
        } else {
            raw as i32
        })
    }
}

fn gfx_metadata(bytes: &[u8], total_size: u64) -> MovieMeta {
    let mut lines = Vec::new();
    let mut problems = Vec::new();
    let sig = bytes.get(..3).unwrap_or(bytes);
    let (compressed, plain_swf) = match sig {
        b"GFX" => (false, false),
        b"CFX" => (true, false),
        b"FWS" => (false, true),
        b"CWS" => (true, true),
        b"ZWS" => {
            problems.push(
                "LZMA-compressed SWF signature (ZWS), not Scaleform GFX/CFX; \
                 header fields past the signature are not read"
                    .to_owned(),
            );
            return MovieMeta {
                kind: MovieKind::Gfx,
                lines,
                problems,
            };
        }
        _ => {
            problems.push(format!(
                "signature \"{}\" is not GFX/CFX (Scaleform) — not a .gfx movie header",
                signature(bytes)
            ));
            return MovieMeta {
                kind: MovieKind::Gfx,
                lines,
                problems,
            };
        }
    };
    if bytes.len() < 8 {
        problems.push(format!(
            "truncated header: {} byte(s), the GFX header alone is 8",
            total_size.min(bytes.len() as u64)
        ));
        return MovieMeta {
            kind: MovieKind::Gfx,
            lines,
            problems,
        };
    }
    let version = bytes[3];
    let declared = u64::from(u32le(bytes, 4).unwrap_or(0));
    lines.push(format!(
        "{} movie ({}), version {version}",
        if plain_swf {
            "SWF-signature"
        } else {
            "Scaleform GFX"
        },
        if compressed {
            "zlib-compressed body"
        } else {
            "uncompressed"
        }
    ));
    if plain_swf {
        problems.push(
            "plain SWF signature (FWS/CWS), not GFX/CFX — the game may still \
             load it, but it was not exported as a .gfx"
                .to_owned(),
        );
    }
    if compressed {
        // Declared length is the *uncompressed* size.
        lines.push(format!(
            "declared uncompressed length {} · file {}",
            crate::util::human_bytes(declared),
            crate::util::human_bytes(total_size)
        ));
        if declared < 8 {
            problems.push(format!(
                "declared uncompressed length {declared} is smaller than the 8-byte header"
            ));
        }
    } else if declared != total_size {
        problems.push(format!(
            "declared length {declared} does not match file size {total_size} \
             (truncated or padded?)"
        ));
    }
    // Body: stage RECT, frame rate, frame count. A
    // compressed body inflates only its first bytes.
    let body: Vec<u8> = if compressed {
        use std::io::Read as _;
        let mut inflated = Vec::with_capacity(64);
        let read = flate2::read::ZlibDecoder::new(&bytes[8..])
            .take(64)
            .read_to_end(&mut inflated);
        match read {
            Ok(_) if !inflated.is_empty() => inflated,
            _ => {
                problems.push(
                    "compressed body does not inflate (zlib) — corrupt or not CFX".to_owned(),
                );
                return MovieMeta {
                    kind: MovieKind::Gfx,
                    lines,
                    problems,
                };
            }
        }
    } else {
        bytes[8..].to_vec()
    };
    let mut reader = BitReader {
        bytes: &body,
        bit: 0,
    };
    let Some(field_bits) = reader.read(5).map(|n| n as usize) else {
        problems.push("truncated body: no stage rectangle".to_owned());
        return MovieMeta {
            kind: MovieKind::Gfx,
            lines,
            problems,
        };
    };
    if field_bits == 0 || field_bits > 31 {
        problems.push(format!(
            "stage rectangle field width {field_bits} bits is not a valid RECT (1–31)"
        ));
        return MovieMeta {
            kind: MovieKind::Gfx,
            lines,
            problems,
        };
    }
    let rect = (
        reader.read_signed(field_bits),
        reader.read_signed(field_bits),
        reader.read_signed(field_bits),
        reader.read_signed(field_bits),
    );
    let (Some(xmin), Some(xmax), Some(ymin), Some(ymax)) = rect else {
        problems.push("truncated body: stage rectangle runs past the available bytes".to_owned());
        return MovieMeta {
            kind: MovieKind::Gfx,
            lines,
            problems,
        };
    };
    let width_twips = i64::from(xmax) - i64::from(xmin);
    let height_twips = i64::from(ymax) - i64::from(ymin);
    if width_twips <= 0 || height_twips <= 0 {
        problems.push(format!(
            "stage rectangle {xmin},{ymin}–{xmax},{ymax} twips has no area"
        ));
    } else {
        lines.push(format!(
            "stage {}×{} px ({width_twips}×{height_twips} twips)",
            width_twips as f64 / 20.0,
            height_twips as f64 / 20.0
        ));
    }
    let after_rect = (5 + 4 * field_bits).div_ceil(8);
    match (u16le(&body, after_rect), u16le(&body, after_rect + 2)) {
        (Some(rate), Some(frames)) => {
            let fps = f64::from(rate) / 256.0;
            if rate == 0 {
                problems.push("frame rate is 0".to_owned());
            }
            if frames == 0 {
                problems.push("frame count is 0".to_owned());
            }
            let mut line = format!("{fps} fps · {frames} frame(s)");
            // Duration from the 8.8 rate without float
            // division by a possibly-zero rate.
            if let Some(duration) = duration_line(u64::from(frames), u64::from(rate), 256) {
                line.push_str(" · ");
                line.push_str(&duration);
            }
            lines.push(line);
        }
        _ => problems.push(
            "truncated body: frame rate / frame count run past the available bytes".to_owned(),
        ),
    }
    MovieMeta {
        kind: MovieKind::Gfx,
        lines,
        problems,
    }
}

// ── Bink 2 ────────────────────────────────────────────────────────────────

const BK2_HEADER_BYTES: usize = 44;
/// Known Bink 2 codec revisions (MultimediaWiki lists
/// a/d/f/g/h/i; FFmpeg also accepts j/k).
const BK2_REVISIONS: &[u8] = b"adfghijk";

fn bk2_metadata(bytes: &[u8], total_size: u64) -> MovieMeta {
    let mut lines = Vec::new();
    let mut problems = Vec::new();
    if bytes.get(..3) != Some(b"KB2".as_slice()) {
        problems.push(format!(
            "signature \"{}\" is not KB2 (Bink 2) — not a .bk2 movie header",
            signature(bytes)
        ));
        return MovieMeta {
            kind: MovieKind::Bk2,
            lines,
            problems,
        };
    }
    if bytes.len() < BK2_HEADER_BYTES {
        problems.push(format!(
            "truncated header: {} byte(s), the Bink header alone is {BK2_HEADER_BYTES}",
            total_size.min(bytes.len() as u64)
        ));
        return MovieMeta {
            kind: MovieKind::Bk2,
            lines,
            problems,
        };
    }
    let revision = bytes[3];
    if BK2_REVISIONS.contains(&revision) {
        lines.push(format!("Bink 2 video, revision {}", revision as char));
    } else {
        lines.push("Bink 2 video".to_owned());
        problems.push(format!(
            "unknown Bink 2 revision byte 0x{revision:02x} (known: a d f g h i j k)"
        ));
    }
    // Header is bounds-checked above; defaults only keep
    // the reads total, they are never reached.
    let field = |offset: usize| u64::from(u32le(bytes, offset).unwrap_or(0));
    let declared_total = field(4) + 8;
    let frames = field(8);
    let largest_frame = field(12);
    let width = field(20);
    let height = field(24);
    let fps_num = field(28);
    let fps_den = field(32);
    let flags = field(36);
    let audio_tracks = field(40);
    if declared_total != total_size {
        problems.push(format!(
            "declared length {declared_total} (size field + 8) does not match \
             file size {total_size} (truncated or padded?)"
        ));
    }
    if width == 0 || height == 0 || width > 32767 || height > 32767 {
        problems.push(format!(
            "dimensions {width}×{height} are outside the Bink range (1–32767)"
        ));
    } else {
        lines.push(format!("{width}×{height} px"));
    }
    let scaling = (flags >> 28) & 0xF;
    let scaling_note = match scaling {
        0 => None,
        1 => Some("height doubled"),
        2 => Some("height interlaced"),
        3 => Some("width doubled"),
        4 => Some("width and height doubled"),
        5 => Some("width and height interlaced"),
        other => {
            problems.push(format!("unknown width/height scaling flag {other}"));
            None
        }
    };
    let mut flag_notes: Vec<&str> = Vec::new();
    if let Some(note) = scaling_note {
        flag_notes.push(note);
    }
    if flags & (1 << 20) != 0 {
        flag_notes.push("alpha plane");
    }
    if flags & (1 << 17) != 0 {
        flag_notes.push("grayscale");
    }
    if !flag_notes.is_empty() {
        lines.push(format!("flags: {}", flag_notes.join(", ")));
    }
    if frames == 0 {
        problems.push("frame count is 0".to_owned());
    }
    if fps_num == 0 || fps_den == 0 {
        problems.push(format!("frame rate {fps_num}/{fps_den} is not a rate"));
    }
    let mut line = format!("{frames} frame(s)");
    if fps_num > 0 && fps_den > 0 {
        use std::fmt::Write as _;
        let _ = write!(
            line,
            " · {} fps ({fps_num}/{fps_den})",
            fps_num as f64 / fps_den as f64
        );
        if let Some(duration) = duration_line(frames, fps_num, fps_den) {
            line.push_str(" · ");
            line.push_str(&duration);
        }
    }
    lines.push(line);
    if largest_frame > total_size {
        problems.push(format!(
            "largest frame size {largest_frame} exceeds the whole file ({total_size})"
        ));
    } else if largest_frame > 0 {
        lines.push(format!(
            "largest frame {}",
            crate::util::human_bytes(largest_frame)
        ));
    }
    if audio_tracks > 256 {
        problems.push(format!(
            "audio track count {audio_tracks} exceeds the Bink maximum (256)"
        ));
        return MovieMeta {
            kind: MovieKind::Bk2,
            lines,
            problems,
        };
    }
    // Descriptor arrays follow the header, grouped: per
    // track (unknown u16, channels u16), then (sample
    // rate u16, flags u16), then track id u32 — 12 bytes
    // per track in total. The frame index (frames+1 u32
    // offsets) follows them.
    let tracks = audio_tracks as usize;
    let descriptors_end = BK2_HEADER_BYTES + tracks * 12;
    let index_end = (descriptors_end as u64).saturating_add((frames + 1) * 4);
    if index_end > total_size {
        problems.push(format!(
            "header + {tracks} audio descriptor(s) + frame index need {index_end} \
             bytes, file is {total_size} (truncated?)"
        ));
    }
    if tracks == 0 {
        lines.push("no audio tracks".to_owned());
    } else if bytes.len() >= descriptors_end {
        let mut track_lines = Vec::new();
        for i in 0..tracks {
            let channels = u16le(bytes, BK2_HEADER_BYTES + i * 4 + 2).unwrap_or(0);
            let rate_offset = BK2_HEADER_BYTES + tracks * 4 + i * 4;
            let rate = u16le(bytes, rate_offset).unwrap_or(0);
            let track_flags = u16le(bytes, rate_offset + 2).unwrap_or(0);
            let mut parts = vec![format!("{rate} Hz")];
            if track_flags & (1 << 13) != 0 || channels == 2 {
                parts.push("stereo".to_owned());
            } else if channels == 1 {
                parts.push("mono".to_owned());
            }
            parts.push(
                if track_flags & (1 << 12) != 0 {
                    "Bink Audio DCT"
                } else {
                    "Bink Audio FFT"
                }
                .to_owned(),
            );
            track_lines.push(parts.join(" "));
        }
        lines.push(format!(
            "{tracks} audio track(s): {}",
            track_lines.join("; ")
        ));
    } else {
        lines.push(format!(
            "{tracks} audio track(s) (descriptors past the read prefix)"
        ));
    }
    MovieMeta {
        kind: MovieKind::Bk2,
        lines,
        problems,
    }
}

#[cfg(test)]
mod tests;
