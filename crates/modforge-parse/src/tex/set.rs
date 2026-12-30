//! Typed split-DDS set unit: part classification, header /
//! format detection, set diagnosis (missing / extra / inert /
//! orphan parts, mip-size arithmetic) and disassembly into
//! split parts. One home for the facts the Browser Textures
//! preview, `tex info`, `--validate` and the importer each
//! used to re-derive from names alone — membership and
//! format come from name **and** header here.
//!
//! Diagnosis is warn-don't-block: a partial override of a
//! vanilla texture (main without parts, parts without a
//! main, no alpha companion) looks exactly like a broken
//! set, so [`OrphanPolicy::PartialOverrideOk`] (the
//! validator) stays silent on orphans while the preview /
//! CLI, which look at one chosen set, report them.

use crate::files::split_dds_base_ref;
use crate::tex::kcd::header_len;
use crate::tex::{Result, TexError};
use std::collections::BTreeMap;
use std::fmt;

/// Which member of a split set a name is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PartKind {
    /// `x.dds` — header + smallest mips.
    Main,
    /// `x.dds.a` — alpha/gloss companion, magic-trimmed header.
    AlphaMain,
    /// `x.dds.N` — colour mip part (`.1` = next larger than main).
    Colour(u32),
    /// `x.dds.Na` — alpha mip part.
    Alpha(u32),
    /// `.0`, `.01`, `.64+`: no loader ever picks these up.
    Inert { alpha: bool },
}

impl PartKind {
    /// Suffix appended to the base (`x.dds`) name.
    #[must_use]
    pub fn suffix(self) -> String {
        match self {
            PartKind::Main => String::new(),
            PartKind::AlphaMain => ".a".to_owned(),
            PartKind::Colour(n) => format!(".{n}"),
            PartKind::Alpha(n) => format!(".{n}a"),
            PartKind::Inert { alpha } => {
                if alpha {
                    ".0a".to_owned()
                } else {
                    ".0".to_owned()
                }
            }
        }
    }
    #[must_use]
    pub const fn is_alpha(self) -> bool {
        matches!(
            self,
            PartKind::AlphaMain | PartKind::Alpha(_) | PartKind::Inert { alpha: true }
        )
    }
    /// Sort rank for display/assembly listings: main first,
    /// then colour parts ascending, alpha main, alpha parts,
    /// inert last.
    #[must_use]
    pub const fn rank(self) -> (u8, u32) {
        match self {
            PartKind::Main => (0, 0),
            PartKind::Colour(n) => (1, n),
            PartKind::AlphaMain => (2, 0),
            PartKind::Alpha(n) => (3, n),
            PartKind::Inert { .. } => (4, 0),
        }
    }
}

/// Classify `inner` as a split-set member: `(base, kind)`
/// with the base's original casing (`x.dds`), or `None` for
/// non-DDS names.
#[must_use]
pub fn part_kind(inner: &str) -> Option<(&str, PartKind)> {
    let base = split_dds_base_ref(inner)?;
    let suffix = &inner[base.len()..];
    let kind = if suffix.is_empty() {
        PartKind::Main
    } else if suffix.eq_ignore_ascii_case(".a") {
        PartKind::AlphaMain
    } else {
        let alpha = suffix.ends_with(['a', 'A']);
        let digits = suffix[1..].trim_end_matches(['a', 'A']);
        match digits.parse::<u32>() {
            Ok(n) if (1..=63).contains(&n) && !digits.starts_with('0') => {
                if alpha {
                    PartKind::Alpha(n)
                } else {
                    PartKind::Colour(n)
                }
            }
            _ => PartKind::Inert { alpha },
        }
    };
    Some((base, kind))
}

/// Bytes per 4x4 block (BC formats) or per pixel
/// (uncompressed) — the only format fact mip sizes need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TexelSize {
    Block(u64),
    Pixel(u64),
}

/// Detected pixel format from the header (never the name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DdsFormat {
    /// Display label: `BC7 sRGB`, `BC5 UNORM`, `RGBA8`, …
    pub label: String,
    /// BC generation 1..=7 when block-compressed.
    pub bc: Option<u8>,
    pub srgb: bool,
    /// The format carries an alpha channel (BC1: 1-bit).
    pub has_alpha: bool,
    pub texel: Option<TexelSize>,
}

/// Parsed main/alpha header facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderInfo {
    pub width: u32,
    pub height: u32,
    /// Declared mip count, only when DDSD_MIPMAPCOUNT claims
    /// one (otherwise the field is unused).
    pub mips: Option<u32>,
    pub format: Option<DdsFormat>,
    /// Header bytes as stored (alpha companion: magic trimmed).
    pub header_len: u64,
    /// Cubemap/array/volume/pitch-padded: payload layout is
    /// not one plain mip chain, so size math must not judge it.
    pub plain_chain: bool,
    /// Novel/odd-but-legal header notes for preview/info
    /// (NPOT, short chain, cubemap, unknown format, …).
    /// Never validation warnings by themselves.
    pub notes: Vec<String>,
}

impl HeaderInfo {
    /// Levels in a full chain down to 1x1.
    #[must_use]
    pub fn full_mips(&self) -> u32 {
        32 - self.width.max(self.height).leading_zeros()
    }
    /// Byte size of mip `i` (0 = largest), when the format's
    /// texel size is known.
    #[must_use]
    pub fn mip_size(&self, i: u32) -> Option<u128> {
        let texel = self.format.as_ref()?.texel?;
        let w = u128::from((self.width >> i).max(1));
        let h = u128::from((self.height >> i).max(1));
        Some(match texel {
            TexelSize::Block(b) => w.div_ceil(4) * h.div_ceil(4) * u128::from(b),
            TexelSize::Pixel(b) => w * h * u128::from(b),
        })
    }
    /// How many split parts a main file of `main_size` bytes
    /// implies: the main payload must be the tail of the
    /// declared chain, the larger mips ship as `.1..N`.
    /// `None` = cannot judge (unknown format / not a plain
    /// chain / payload matches no tail).
    #[must_use]
    pub fn expected_parts(&self, main_size: u64) -> Option<u32> {
        let mips = self.mips?;
        if !self.plain_chain || main_size < self.header_len {
            return None;
        }
        let tail = u128::from(main_size - self.header_len);
        let mut suffix = 0u128;
        // k = mips in the main file; walk k from 0 upward so
        // the first (smallest) matching tail wins, exactly
        // like the validator's suffix table.
        if tail == 0 {
            return Some(mips);
        }
        for i in (0..mips).rev() {
            suffix += self.mip_size(i)?;
            if suffix == tail {
                return Some(i);
            }
            if suffix > tail {
                return None;
            }
        }
        None
    }
}

/// Magic (4) + DDS_HEADER (124); a DX10 header adds 20 more.
pub const DDS_HEADER_BYTES: u64 = 128;
pub const DDS_DX10_HEADER_BYTES: u64 = 148;
/// Alpha companion header: the 124-byte DDS header without
/// the 4-byte magic (144 with the DX10 extension).
pub const ALPHA_HEADER_BYTES: u64 = 124;
pub const ALPHA_PREFIX_BYTES: u64 = 144;

/// Problems in a main `.dds` header, joined; `None` =
/// nothing to flag. `bytes` is the first
/// [`DDS_DX10_HEADER_BYTES`] bytes (or the whole file when
/// shorter — under a header is the truncated check's call,
/// reported by name+size, so this stays silent there),
/// `total_size` the entry's full size. Only shapes that
/// cannot be a texture are flagged — magic, the two fixed
/// header sizes, zero dimensions, a mip count larger than
/// the dimensions can hold (or zero while the mip flag
/// claims one), a FourCC pixel format with no FourCC, a
/// DX10 FourCC whose extension header is cut off or names
/// no format. NPOT dimensions and unusual formats are the
/// mod's business (UI textures are legitimately NPOT).
#[must_use]
pub fn header_problems(bytes: &[u8], total_size: u64) -> Option<String> {
    if bytes.len() < DDS_HEADER_BYTES as usize {
        return None;
    }
    let u32_at = |off: usize| {
        u32::from_le_bytes(
            bytes[off..off + 4]
                .try_into()
                .expect("header slice checked"),
        )
    };
    let mut problems: Vec<String> = Vec::new();
    if &bytes[..4] != b"DDS " {
        problems.push("bad magic (not \"DDS \")".to_owned());
    }
    if u32_at(4) != 124 {
        problems.push(format!("header size {} (want 124)", u32_at(4)));
    }
    let (height, width) = (u32_at(12), u32_at(16));
    if width == 0 || height == 0 {
        problems.push(format!("zero dimension ({width}x{height})"));
    } else if u32_at(8) & 0x2_0000 != 0 {
        // DDSD_MIPMAPCOUNT: only then is dwMipMapCount
        // meaningful — without the flag the field is unused
        // and writers leave anything in it.
        let max_mips = 32 - width.max(height).leading_zeros();
        let mips = u32_at(28);
        if mips > max_mips {
            problems.push(format!(
                "mip count {mips} exceeds the {max_mips} levels {width}x{height} can hold"
            ));
        } else if mips == 0 {
            problems.push("mip flag set but mip count is 0".to_owned());
        }
    }
    if u32_at(76) != 32 {
        problems.push(format!("pixel-format size {} (want 32)", u32_at(76)));
    }
    let four_cc = &bytes[84..88];
    // DDPF_FOURCC gates the field: without it those bytes are
    // the RGB bit count/masks union, not a FourCC at all.
    let has_four_cc = u32_at(80) & 0x4 != 0;
    if has_four_cc && four_cc == [0, 0, 0, 0] {
        problems.push("FourCC pixel format with no FourCC".to_owned());
    }
    if has_four_cc && four_cc == b"DX10" {
        if total_size < DDS_DX10_HEADER_BYTES {
            problems.push(format!(
                "DX10 header cut off ({total_size} bytes, want at least {DDS_DX10_HEADER_BYTES})"
            ));
        } else if bytes.len() >= 132 && u32_at(128) == 0 {
            problems.push("DX10 header names no DXGI format".to_owned());
        }
    }
    (!problems.is_empty()).then(|| problems.join("; "))
}

fn dxgi_format(id: u32) -> Option<DdsFormat> {
    let (label, bc, srgb, has_alpha, texel) = match id {
        28 => ("RGBA8 UNORM", None, false, true, Some(TexelSize::Pixel(4))),
        29 => ("RGBA8 sRGB", None, true, true, Some(TexelSize::Pixel(4))),
        61 => ("R8 UNORM", None, false, false, Some(TexelSize::Pixel(1))),
        71 => ("BC1 UNORM", Some(1), false, true, Some(TexelSize::Block(8))),
        72 => ("BC1 sRGB", Some(1), true, true, Some(TexelSize::Block(8))),
        74 => (
            "BC2 UNORM",
            Some(2),
            false,
            true,
            Some(TexelSize::Block(16)),
        ),
        75 => ("BC2 sRGB", Some(2), true, true, Some(TexelSize::Block(16))),
        77 => (
            "BC3 UNORM",
            Some(3),
            false,
            true,
            Some(TexelSize::Block(16)),
        ),
        78 => ("BC3 sRGB", Some(3), true, true, Some(TexelSize::Block(16))),
        80 => (
            "BC4 UNORM",
            Some(4),
            false,
            false,
            Some(TexelSize::Block(8)),
        ),
        81 => (
            "BC4 SNORM",
            Some(4),
            false,
            false,
            Some(TexelSize::Block(8)),
        ),
        83 => (
            "BC5 UNORM",
            Some(5),
            false,
            false,
            Some(TexelSize::Block(16)),
        ),
        84 => (
            "BC5 SNORM",
            Some(5),
            false,
            false,
            Some(TexelSize::Block(16)),
        ),
        95 => (
            "BC6H UF16",
            Some(6),
            false,
            false,
            Some(TexelSize::Block(16)),
        ),
        96 => (
            "BC6H SF16",
            Some(6),
            false,
            false,
            Some(TexelSize::Block(16)),
        ),
        98 => (
            "BC7 UNORM",
            Some(7),
            false,
            true,
            Some(TexelSize::Block(16)),
        ),
        99 => ("BC7 sRGB", Some(7), true, true, Some(TexelSize::Block(16))),
        _ => return None,
    };
    Some(DdsFormat {
        label: label.to_owned(),
        bc,
        srgb,
        has_alpha,
        texel,
    })
}

fn fourcc_format(four_cc: &[u8]) -> Option<DdsFormat> {
    let (label, bc, has_alpha, texel) = match four_cc {
        b"DXT1" => ("BC1 (DXT1)", 1, true, TexelSize::Block(8)),
        b"DXT2" | b"DXT3" => ("BC2 (DXT3)", 2, true, TexelSize::Block(16)),
        b"DXT4" | b"DXT5" => ("BC3 (DXT5)", 3, true, TexelSize::Block(16)),
        b"ATI1" | b"BC4U" => ("BC4 UNORM", 4, false, TexelSize::Block(8)),
        b"BC4S" => ("BC4 SNORM", 4, false, TexelSize::Block(8)),
        b"ATI2" | b"BC5U" => ("BC5 UNORM", 5, false, TexelSize::Block(16)),
        b"BC5S" => ("BC5 SNORM", 5, false, TexelSize::Block(16)),
        _ => return None,
    };
    Some(DdsFormat {
        label: label.to_owned(),
        bc: Some(bc),
        // Legacy FourCC carries no sRGB tag; the game may
        // still sample it as sRGB by material slot.
        srgb: false,
        has_alpha,
        texel: Some(texel),
    })
}

/// Parse a main (magic present) or alpha (magic trimmed)
/// header prefix. `None` = the header already earned an
/// invalid/truncated finding; set math stays silent then.
#[must_use]
pub fn parse_header(bytes: &[u8], total_size: u64, trimmed_magic: bool) -> Option<HeaderInfo> {
    let owned;
    let bytes = if trimmed_magic {
        owned = [b"DDS ".as_slice(), bytes].concat();
        &owned
    } else {
        bytes
    };
    let total = total_size + u64::from(trimmed_magic) * 4;
    if header_problems(bytes, total).is_some() || bytes.len() < 128 {
        return None;
    }
    let u32_at = |off: usize| {
        u32::from_le_bytes(
            bytes[off..off + 4]
                .try_into()
                .expect("header slice checked"),
        )
    };
    let flags = u32_at(8);
    let pf_flags = u32_at(80);
    let four_cc = &bytes[84..88];
    let dx10 = pf_flags & 0x4 != 0 && four_cc == b"DX10";
    let format = if dx10 && bytes.len() >= 132 {
        dxgi_format(u32_at(128))
    } else if pf_flags & 0x4 != 0 {
        fourcc_format(four_cc)
    } else {
        // Uncompressed: bit count is the union member here.
        let bits = u32_at(88);
        let texel = match bits {
            8 => Some(TexelSize::Pixel(1)),
            16 => Some(TexelSize::Pixel(2)),
            24 => Some(TexelSize::Pixel(3)),
            32 => Some(TexelSize::Pixel(4)),
            _ => None,
        };
        texel.map(|texel| DdsFormat {
            label: format!("uncompressed {bits}-bit"),
            bc: None,
            srgb: false,
            has_alpha: pf_flags & 0x1 != 0,
            texel: Some(texel),
        })
    };
    let (width, height) = (u32_at(16), u32_at(12));
    let pitch_padded = flags & 0x8 != 0
        && matches!(
            format.as_ref().and_then(|f| f.texel),
            Some(TexelSize::Pixel(bpp)) if u64::from(u32_at(20)) > u64::from(width) * bpp
        );
    let cube_or_volume = u32_at(112) & 0x20_0200 != 0 || flags & 0x80_0000 != 0;
    let dx10_array = dx10
        && bytes.len() >= 144
        && (u32_at(132) != 3 || u32_at(136) & 0x4 != 0 || u32_at(140) > 1);
    let mips = (flags & 0x2_0000 != 0).then(|| u32_at(28));
    let mut info = HeaderInfo {
        width,
        height,
        mips,
        format,
        header_len: if dx10 { 148 } else { 128 } - u64::from(trimmed_magic) * 4,
        plain_chain: !pitch_padded && !cube_or_volume && !dx10_array,
        notes: Vec::new(),
    };
    let mut notes = Vec::new();
    if info.format.is_none() {
        notes.push("unknown pixel format (size math skipped)".to_owned());
    }
    if !width.is_power_of_two() || !height.is_power_of_two() {
        notes.push(format!("non-power-of-two dimensions {width}x{height}"));
    }
    match mips {
        None => notes.push("no mip-count flag (single level assumed)".to_owned()),
        Some(m) if m < info.full_mips() => {
            notes.push(format!(
                "mip chain stops at {m} of {} levels (not down to 1x1)",
                info.full_mips()
            ));
        }
        _ => {}
    }
    if cube_or_volume || dx10_array {
        notes.push("cubemap/array/volume layout (not a plain mip chain)".to_owned());
    }
    if pitch_padded {
        notes.push("pitch-padded rows (not a plain mip chain)".to_owned());
    }
    info.notes = notes;
    Some(info)
}

/// One chain (colour or alpha) as shipped: names + sizes,
/// plus the main header when it could be read.
#[derive(Debug, Clone, Default)]
pub struct ChainInput {
    pub main_size: Option<u64>,
    pub header: Option<HeaderInfo>,
    /// Header present but invalid/unreadable: already
    /// reported, set math suppressed.
    pub header_bad: bool,
    /// Part number -> shipped size.
    pub parts: BTreeMap<u32, u64>,
    /// Inert suffixes as written (`.0`, `.01`, …).
    pub inert: Vec<String>,
}

/// Whether parts without a main are diagnosed. A mod
/// shipping only some parts of a vanilla texture is a
/// legitimate partial override; one chosen set in the
/// preview/CLI has no such excuse to stay silent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrphanPolicy {
    PartialOverrideOk,
    Report,
}

/// One diagnosed set problem. `Display` is the exact
/// wording the validator has always shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetProblem {
    InertPart {
        alpha: bool,
        suffix: String,
    },
    TailMismatch {
        alpha: bool,
        tail: u128,
        wants: Vec<u128>,
        more: bool,
    },
    ExtraPart {
        alpha: bool,
        n: u32,
        mips: u32,
    },
    WrongPartSize {
        alpha: bool,
        n: u32,
        size: u64,
        want: u128,
        width: u32,
        height: u32,
    },
    MissingParts {
        alpha: bool,
        missing: Vec<u32>,
    },
    AlphaTooShort {
        size: u64,
    },
    AlphaHeaderInvalid,
    AlphaDimensionMismatch {
        alpha_width: u32,
        alpha_height: u32,
        width: u32,
        height: u32,
    },
    /// Parts shipped with no main to hold the header.
    OrphanParts {
        alpha: bool,
        parts: Vec<u32>,
    },
    /// Alpha parts/companion with no colour main at all.
    AlphaWithoutColour,
}

impl fmt::Display for SetProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let a = |alpha: bool| if alpha { "a" } else { "" };
        let label = |alpha: bool| if alpha { "alpha " } else { "" };
        match self {
            SetProblem::InertPart { alpha, suffix } => write!(
                f,
                "{}part {suffix} is never loaded (parts are .1, .2, …{})",
                label(*alpha),
                a(*alpha)
            ),
            SetProblem::TailMismatch {
                alpha,
                tail,
                wants,
                more,
            } => write!(
                f,
                "{}main payload is {tail} bytes, matching no mip-chain tail (want {}{})",
                label(*alpha),
                wants
                    .iter()
                    .map(u128::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
                if *more { ", …" } else { "" }
            ),
            SetProblem::ExtraPart { alpha, n, mips } => write!(
                f,
                "{}part .{n}{} shipped but the {mips}-mip chain has no slot for it",
                label(*alpha),
                a(*alpha)
            ),
            SetProblem::WrongPartSize {
                alpha,
                n,
                size,
                want,
                width,
                height,
            } => write!(
                f,
                "{}part .{n}{} is {size} bytes, want {want} for its {width}x{height} mip",
                label(*alpha),
                a(*alpha)
            ),
            SetProblem::MissingParts { alpha, missing } => {
                let listed: Vec<String> = missing
                    .iter()
                    .take(8)
                    .map(|n| format!(".{n}{}", a(*alpha)))
                    .collect();
                write!(
                    f,
                    "missing {}part(s) {}{}",
                    label(*alpha),
                    listed.join(", "),
                    if missing.len() > 8 {
                        format!(" and {} more", missing.len() - 8)
                    } else {
                        String::new()
                    }
                )
            }
            SetProblem::AlphaTooShort { size } => write!(
                f,
                "alpha companion .a is {size} bytes, shorter than its {ALPHA_HEADER_BYTES}-byte header"
            ),
            SetProblem::AlphaHeaderInvalid => {
                f.write_str("alpha companion header is invalid")
            }
            SetProblem::AlphaDimensionMismatch {
                alpha_width,
                alpha_height,
                width,
                height,
            } => write!(
                f,
                "alpha companion is {alpha_width}x{alpha_height}, colour main is {width}x{height}"
            ),
            SetProblem::OrphanParts { alpha, parts } => {
                let listed: Vec<String> =
                    parts.iter().map(|n| format!(".{n}{}", a(*alpha))).collect();
                write!(
                    f,
                    "{}part(s) {} shipped without a main {} to hold the header",
                    label(*alpha),
                    listed.join(", "),
                    if *alpha { ".dds.a" } else { ".dds" }
                )
            }
            SetProblem::AlphaWithoutColour => {
                f.write_str("alpha companion shipped without a colour main .dds")
            }
        }
    }
}

/// Diagnose one split set. `supplied(alpha, n)` reports a
/// part another origin (loose vs pak, base game) supplies,
/// suppressing its missing-part problem. Missing parts
/// warn only when this set ships at least one part of that
/// chain (a set with a hole).
#[must_use]
pub fn diagnose_set(
    colour: &ChainInput,
    alpha: &ChainInput,
    orphans: OrphanPolicy,
    supplied: &dyn Fn(bool, u32) -> bool,
) -> Vec<SetProblem> {
    let mut problems = chain_problems(colour, false, supplied);
    problems.extend(alpha_problems(colour, alpha, supplied));
    if orphans == OrphanPolicy::Report {
        if colour.main_size.is_none() && !colour.parts.is_empty() {
            problems.push(SetProblem::OrphanParts {
                alpha: false,
                parts: colour.parts.keys().copied().collect(),
            });
        }
        if alpha.main_size.is_none() && !alpha.parts.is_empty() {
            problems.push(SetProblem::OrphanParts {
                alpha: true,
                parts: alpha.parts.keys().copied().collect(),
            });
        }
        if colour.main_size.is_none()
            && colour.parts.is_empty()
            && (alpha.main_size.is_some() || !alpha.parts.is_empty())
        {
            problems.push(SetProblem::AlphaWithoutColour);
        }
    }
    problems
}

fn alpha_problems(
    colour: &ChainInput,
    alpha: &ChainInput,
    supplied: &dyn Fn(bool, u32) -> bool,
) -> Vec<SetProblem> {
    let Some(size) = alpha.main_size else {
        return Vec::new();
    };
    let mut problems = Vec::new();
    if size < ALPHA_HEADER_BYTES {
        problems.push(SetProblem::AlphaTooShort { size });
        return problems;
    }
    if alpha.header_bad {
        problems.push(SetProblem::AlphaHeaderInvalid);
        return problems;
    }
    if let (Some(a), Some(c)) = (&alpha.header, &colour.header)
        && (a.width, a.height) != (c.width, c.height)
    {
        problems.push(SetProblem::AlphaDimensionMismatch {
            alpha_width: a.width,
            alpha_height: a.height,
            width: c.width,
            height: c.height,
        });
    }
    problems.extend(chain_problems(alpha, true, supplied));
    problems
}

/// Internal arithmetic of one chain (colour or alpha).
fn chain_problems(
    chain: &ChainInput,
    alpha: bool,
    supplied: &dyn Fn(bool, u32) -> bool,
) -> Vec<SetProblem> {
    let mut problems = Vec::new();
    if chain.main_size.is_some() {
        for inert in &chain.inert {
            problems.push(SetProblem::InertPart {
                alpha,
                suffix: inert.clone(),
            });
        }
    }
    let (Some(main_size), Some(header)) = (chain.main_size, &chain.header) else {
        return problems;
    };
    let Some(mips) = header.mips else {
        return problems;
    };
    if !header.plain_chain || main_size < header.header_len {
        return problems;
    }
    // Suffix sums: payload of the smallest k mips, k = 0..=mips.
    let mut suffix = vec![0u128];
    for i in (0..mips).rev() {
        let Some(size) = header.mip_size(i) else {
            return problems;
        };
        suffix.push(suffix.last().expect("seeded") + size);
    }
    let tail = u128::from(main_size - header.header_len);
    let Some(k) = suffix.iter().position(|&sum| sum == tail) else {
        problems.push(SetProblem::TailMismatch {
            alpha,
            tail,
            wants: suffix.iter().take(9).copied().collect(),
            more: suffix.len() > 9,
        });
        return problems;
    };
    let expected_parts = mips - k as u32;
    for (&n, &size) in &chain.parts {
        if n > expected_parts {
            problems.push(SetProblem::ExtraPart { alpha, n, mips });
        } else {
            let i = expected_parts - n;
            let want = header.mip_size(i).expect("suffix sizes computed");
            if u128::from(size) != want {
                problems.push(SetProblem::WrongPartSize {
                    alpha,
                    n,
                    size,
                    want,
                    width: (header.width >> i).max(1),
                    height: (header.height >> i).max(1),
                });
            }
        }
    }
    if !chain.parts.is_empty() {
        let missing: Vec<u32> = (1..=expected_parts)
            .filter(|n| !chain.parts.contains_key(n) && !supplied(alpha, *n))
            .collect();
        if !missing.is_empty() {
            problems.push(SetProblem::MissingParts { alpha, missing });
        }
    }
    problems
}

/// Build the two chain inputs from `(inner, size)` members
/// plus optional main/alpha header prefixes — the shape
/// preview/CLI diagnosis starts from. Members of other
/// sets / non-DDS names are ignored; duplicate parts keep
/// the first size (callers that must detect ambiguity,
/// like the validator, track it themselves).
#[must_use]
pub fn chains_from_members<'a>(
    members: impl IntoIterator<Item = (&'a str, u64)>,
    colour_header: Option<(&[u8], u64)>,
    alpha_header: Option<(&[u8], u64)>,
) -> (ChainInput, ChainInput) {
    let (mut colour, mut alpha) = (ChainInput::default(), ChainInput::default());
    for (inner, size) in members {
        let Some((base, kind)) = part_kind(inner) else {
            continue;
        };
        let suffix = &inner[base.len()..];
        match kind {
            PartKind::Main => {
                colour.main_size.get_or_insert(size);
            }
            PartKind::AlphaMain => {
                alpha.main_size.get_or_insert(size);
            }
            PartKind::Colour(n) => {
                colour.parts.entry(n).or_insert(size);
            }
            PartKind::Alpha(n) => {
                alpha.parts.entry(n).or_insert(size);
            }
            PartKind::Inert { alpha: is_alpha } => {
                if is_alpha {
                    alpha.inert.push(suffix.to_owned());
                } else {
                    colour.inert.push(suffix.to_owned());
                }
            }
        };
    }
    if let Some((bytes, total)) = colour_header {
        match parse_header(bytes, total, false) {
            Some(info) => colour.header = Some(info),
            None => colour.header_bad = true,
        }
    }
    if let Some((bytes, total)) = alpha_header {
        match parse_header(bytes, total, true) {
            Some(info) => alpha.header = Some(info),
            None => alpha.header_bad = true,
        }
    }
    (colour, alpha)
}

/// Disassemble a complete DDS into KCD split parts:
/// `(suffix, bytes)` with the main first (`""`, or `".a"`
/// with the magic trimmed for the alpha companion), then
/// `.1`, `.2`, … larger mips. Header + smallest mips
/// (max dimension ≤ 64) stay in the main file, as the game
/// ships them. Pure: the importer writes these, tests and
/// replace-in-place plan with them.
pub fn split_parts(bytes: &[u8], alpha: bool) -> Result<Vec<(String, Vec<u8>)>> {
    let dds = rusty_dds::DdsView::parse(bytes)?; // zero-copy: only sizes/dims needed
    let hl = header_len(bytes)?;
    let mips = dds.header.mip_map_count.unwrap_or(1).max(1) as usize;
    let mut sizes = Vec::with_capacity(mips);
    for m in 0..mips {
        sizes.push(
            dds.surface(rusty_dds::SubresourceId::new(m as u32, 0, 0))?
                .data
                .len(),
        );
    }
    let data = &bytes[hl..];
    if sizes.iter().sum::<usize>() != data.len() {
        return Err(TexError::msg("encoded DDS payload size mismatch"));
    }
    // first mip that goes into the main file
    let mut first_small = mips - 1;
    for m in 0..mips {
        let (w, h, _) = dds.mip_dimensions(m as u32)?;
        if w.max(h) <= 64 {
            first_small = m;
            break;
        }
    }
    let suffix = if alpha { "a" } else { "" };
    let offset_of = |m: usize| sizes[..m].iter().sum::<usize>();
    let tail = &data[offset_of(first_small)..];
    let mut main = Vec::with_capacity(hl + tail.len());
    // companion header has no DDS magic
    main.extend_from_slice(&bytes[if alpha { 4 } else { 0 }..hl]);
    main.extend_from_slice(tail);
    let mut out = vec![(
        if alpha {
            ".a".to_owned()
        } else {
            String::new()
        },
        main,
    )];
    let mut part = 0usize;
    for m in (0..first_small).rev() {
        part += 1;
        out.push((
            format!(".{part}{suffix}"),
            data[offset_of(m)..offset_of(m + 1)].to_vec(),
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
