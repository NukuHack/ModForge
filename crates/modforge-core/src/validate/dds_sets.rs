//! Split-DDS set consistency for the folder checker.
//!
//! What can honestly be checked from names, sizes and the
//! main/alpha headers alone (no vanilla index, no material
//! context): the shipped set's internal arithmetic. The main
//! file's payload must be a tail of the declared mip chain,
//! each shipped part must be exactly its mip's size, parts
//! beyond the chain (or with inert names like `.0`) are never
//! loaded as intended, and a shipped alpha companion must
//! have a valid header at the colour texture's dimensions.
//!
//! What is deliberately not flagged, because a partial
//! override of a vanilla texture looks exactly like it: a
//! main with no parts, parts with no main, an absent alpha
//! companion (opaque textures have none), non-power-of-two
//! dimensions (UI textures are legitimately NPOT; no profile
//! in the tex engine requires POT), and a declared chain
//! shorter than a full chain to 1x1. Missing parts warn only
//! when the author ships at least one part of that chain
//! (a set with a hole) and no other origin in the mod
//! supplies the part — the base game still may, hence a
//! warning with that caveat, never an error.

use super::{dds_header_problems, Collector, FindingKind, Origin};
use std::collections::{BTreeMap, BTreeSet};

/// Alpha companion header: the 124-byte DDS header without
/// the 4-byte magic (144 with the DX10 extension).
const ALPHA_HEADER_BYTES: u64 = 124;
pub(super) const ALPHA_PREFIX_BYTES: u64 = 144;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PartKind {
    Main,
    AlphaMain,
    Colour(u32),
    Alpha(u32),
    /// `.0`, `.01`, `.64+`: no loader ever picks these up.
    Inert {
        alpha: bool,
    },
}

fn part_kind(inner: &str) -> Option<(&str, PartKind)> {
    let base = crate::files::split_dds_base_ref(inner)?;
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

/// Whether `inner` is an alpha companion main (`.dds.a`).
pub(super) fn is_alpha_dds(inner: &str) -> bool {
    matches!(part_kind(inner), Some((_, PartKind::AlphaMain)))
}

/// Bytes per 4x4 block (BC formats) or per pixel
/// (uncompressed) — the only format fact mip sizes need.
#[derive(Debug, Clone, Copy)]
enum TexelSize {
    Block(u64),
    Pixel(u64),
}

#[derive(Debug, Clone, Copy)]
struct HeaderInfo {
    width: u32,
    height: u32,
    /// Declared mip count, only when DDSD_MIPMAPCOUNT claims
    /// one (otherwise the field is unused).
    mips: Option<u32>,
    texel: Option<TexelSize>,
    header_len: u64,
    /// Cubemap/array/volume/pitch-padded: payload layout is
    /// not one plain mip chain, so size math must not judge it.
    plain_chain: bool,
}

/// Parse a main (magic present) or alpha (magic trimmed)
/// header prefix. `None` = the header already earned an
/// invalid/truncated finding; set math stays silent then.
fn parse_header(bytes: &[u8], total_size: u64, trimmed_magic: bool) -> Option<HeaderInfo> {
    let owned;
    let bytes = if trimmed_magic {
        owned = [b"DDS ".as_slice(), bytes].concat();
        &owned
    } else {
        bytes
    };
    let total = total_size + u64::from(trimmed_magic) * 4;
    if dds_header_problems(bytes, total).is_some() || bytes.len() < 128 {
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
    let texel = if dx10 && bytes.len() >= 132 {
        match u32_at(128) {
            71 | 72 | 80 | 81 => Some(TexelSize::Block(8)),
            74 | 75 | 77 | 78 | 83 | 84 | 95 | 96 | 98 | 99 => Some(TexelSize::Block(16)),
            28 | 29 => Some(TexelSize::Pixel(4)),
            61 => Some(TexelSize::Pixel(1)),
            _ => None,
        }
    } else if pf_flags & 0x4 != 0 {
        match four_cc {
            b"DXT1" | b"ATI1" | b"BC4U" | b"BC4S" => Some(TexelSize::Block(8)),
            b"DXT2" | b"DXT3" | b"DXT4" | b"DXT5" | b"ATI2" | b"BC5U" | b"BC5S" => {
                Some(TexelSize::Block(16))
            }
            _ => None,
        }
    } else {
        // Uncompressed: bit count is the union member here.
        match u32_at(88) {
            8 => Some(TexelSize::Pixel(1)),
            16 => Some(TexelSize::Pixel(2)),
            24 => Some(TexelSize::Pixel(3)),
            32 => Some(TexelSize::Pixel(4)),
            _ => None,
        }
    };
    let (width, height) = (u32_at(16), u32_at(12));
    let pitch_padded = flags & 0x8 != 0
        && matches!(texel, Some(TexelSize::Pixel(bpp)) if u64::from(u32_at(20)) > u64::from(width) * bpp);
    let cube_or_volume = u32_at(112) & 0x20_0200 != 0 || flags & 0x80_0000 != 0;
    let dx10_array = dx10
        && bytes.len() >= 144
        && (u32_at(132) != 3 || u32_at(136) & 0x4 != 0 || u32_at(140) > 1);
    Some(HeaderInfo {
        width,
        height,
        mips: (flags & 0x2_0000 != 0).then(|| u32_at(28)),
        texel,
        header_len: if dx10 { 148 } else { 128 } - u64::from(trimmed_magic) * 4,
        plain_chain: !pitch_padded && !cube_or_volume && !dx10_array,
    })
}

#[derive(Debug, Default)]
struct Chain {
    main_size: Option<u64>,
    header: Option<HeaderInfo>,
    /// Header present but invalid/unreadable: already
    /// reported, set math suppressed.
    header_bad: bool,
    parts: BTreeMap<u32, u64>,
    inert: Vec<String>,
}

#[derive(Debug, Default)]
struct DdsSet {
    colour: Chain,
    alpha: Chain,
    /// Same part twice in one origin with differing sizes:
    /// which copy the game loads is unknowable here.
    ambiguous: bool,
}

/// Split sets by (origin, lowercased base), plus every
/// shipped part across origins for missing-part suppression
/// (the game VFS overlays loose and pak copies).
#[derive(Default)]
pub(super) struct DdsSets {
    sets: BTreeMap<(String, String), (String, Origin, DdsSet)>,
    shipped: BTreeSet<(String, String)>,
}

impl DdsSets {
    fn set_mut(&mut self, base: &str, origin: &Origin, display_base: &str) -> &mut DdsSet {
        &mut self
            .sets
            .entry((
                origin.as_str().to_ascii_lowercase(),
                base.to_ascii_lowercase(),
            ))
            .or_insert_with(|| (display_base.to_owned(), origin.clone(), DdsSet::default()))
            .2
    }

    /// Record one shipped file/entry by name + size.
    /// `inner` is Data-relative (grouping + cross-origin
    /// identity), `display` the reported path form.
    pub(super) fn observe(&mut self, inner: &str, size: u64, origin: &Origin, display: &str) {
        let Some((base, kind)) = part_kind(inner) else {
            return;
        };
        self.shipped.insert((
            base.to_ascii_lowercase(),
            inner[base.len()..].to_ascii_lowercase(),
        ));
        let display_base = &display[..display.len() - (inner.len() - base.len())];
        let set = self.set_mut(base, origin, display_base);
        const fn record(slot: &mut Option<u64>, size: u64, ambiguous: &mut bool) {
            match slot {
                Some(existing) if *existing != size => *ambiguous = true,
                _ => *slot = Some(size),
            }
        }
        match kind {
            PartKind::Main => record(&mut set.colour.main_size, size, &mut set.ambiguous),
            PartKind::AlphaMain => record(&mut set.alpha.main_size, size, &mut set.ambiguous),
            PartKind::Colour(n) | PartKind::Alpha(n) => {
                let chain = if matches!(kind, PartKind::Alpha(_)) {
                    &mut set.alpha
                } else {
                    &mut set.colour
                };
                match chain.parts.get(&n) {
                    Some(&existing) if existing != size => set.ambiguous = true,
                    _ => {
                        chain.parts.insert(n, size);
                    }
                }
            }
            PartKind::Inert { alpha } => {
                let chain = if alpha {
                    &mut set.alpha
                } else {
                    &mut set.colour
                };
                chain.inert.push(inner[base.len()..].to_owned());
            }
        }
    }

    /// Record a main/alpha header prefix (already reported
    /// by the caller when invalid).
    pub(super) fn observe_header(
        &mut self,
        inner: &str,
        bytes: &[u8],
        total_size: u64,
        origin: &Origin,
        display: &str,
    ) {
        let Some((base, kind)) = part_kind(inner) else {
            return;
        };
        let display_base = &display[..display.len() - (inner.len() - base.len())];
        let set = self.set_mut(base, origin, display_base);
        let (chain, trimmed) = match kind {
            PartKind::Main => (&mut set.colour, false),
            PartKind::AlphaMain => (&mut set.alpha, true),
            _ => return,
        };
        match parse_header(bytes, total_size, trimmed) {
            Some(info) => chain.header = Some(info),
            None => chain.header_bad = true,
        }
    }

    pub(super) fn finish(self, collector: &mut Collector) {
        for ((_, base_lower), (display_base, origin, set)) in self.sets {
            if set.ambiguous {
                continue;
            }
            let mut problems = Vec::new();
            problems.extend(chain_problems(
                &set.colour,
                &base_lower,
                false,
                &self.shipped,
            ));
            problems.extend(alpha_problems(&set, &base_lower, &self.shipped));
            if problems.is_empty() {
                continue;
            }
            let path = if set.colour.main_size.is_some() {
                display_base
            } else {
                format!("{display_base}.a")
            };
            collector.push(
                FindingKind::IncompleteDdsSet,
                path,
                origin,
                problems.join("; "),
            );
        }
    }
}

fn alpha_problems(
    set: &DdsSet,
    base_lower: &str,
    shipped: &BTreeSet<(String, String)>,
) -> Vec<String> {
    let alpha = &set.alpha;
    let Some(size) = alpha.main_size else {
        return Vec::new();
    };
    let mut problems = Vec::new();
    if size < ALPHA_HEADER_BYTES {
        problems.push(format!(
            "alpha companion .a is {size} bytes, shorter than its {ALPHA_HEADER_BYTES}-byte header"
        ));
        return problems;
    }
    if alpha.header_bad {
        problems.push("alpha companion header is invalid".to_owned());
        return problems;
    }
    if let (Some(a), Some(c)) = (alpha.header, set.colour.header)
        && (a.width, a.height) != (c.width, c.height)
    {
        problems.push(format!(
            "alpha companion is {}x{}, colour main is {}x{}",
            a.width, a.height, c.width, c.height
        ));
    }
    problems.extend(chain_problems(alpha, base_lower, true, shipped));
    problems
}

/// Internal arithmetic of one chain (colour or alpha).
fn chain_problems(
    chain: &Chain,
    base_lower: &str,
    alpha: bool,
    shipped: &BTreeSet<(String, String)>,
) -> Vec<String> {
    let label = if alpha { "alpha " } else { "" };
    let mut problems = Vec::new();
    if chain.main_size.is_some() {
        for inert in &chain.inert {
            problems.push(format!(
                "{label}part {inert} is never loaded (parts are .1, .2, …{})",
                if alpha { "a" } else { "" }
            ));
        }
    }
    let (Some(main_size), Some(header)) = (chain.main_size, chain.header) else {
        return problems;
    };
    let (Some(mips), Some(texel)) = (header.mips, header.texel) else {
        return problems;
    };
    if !header.plain_chain || main_size < header.header_len {
        return problems;
    }
    let mip_size = |i: u32| -> u128 {
        let w = u128::from((header.width >> i).max(1));
        let h = u128::from((header.height >> i).max(1));
        match texel {
            TexelSize::Block(b) => w.div_ceil(4) * h.div_ceil(4) * u128::from(b),
            TexelSize::Pixel(b) => w * h * u128::from(b),
        }
    };
    // Suffix sums: payload of the smallest k mips, k = 0..=mips.
    let mut suffix = vec![0u128];
    for i in (0..mips).rev() {
        suffix.push(suffix.last().expect("seeded") + mip_size(i));
    }
    let tail = u128::from(main_size - header.header_len);
    let Some(k) = suffix.iter().position(|&sum| sum == tail) else {
        let wants: Vec<String> = suffix.iter().take(9).map(u128::to_string).collect();
        problems.push(format!(
            "{label}main payload is {tail} bytes, matching no mip-chain tail (want {}{})",
            wants.join(", "),
            if suffix.len() > 9 { ", …" } else { "" }
        ));
        return problems;
    };
    let expected_parts = mips - k as u32;
    for (&n, &size) in &chain.parts {
        if n > expected_parts {
            problems.push(format!(
                "{label}part .{n}{} shipped but the {mips}-mip chain has no slot for it",
                if alpha { "a" } else { "" }
            ));
        } else {
            let want = mip_size(expected_parts - n);
            if u128::from(size) != want {
                let i = expected_parts - n;
                problems.push(format!(
                    "{label}part .{n}{} is {size} bytes, want {want} for its {}x{} mip",
                    if alpha { "a" } else { "" },
                    (header.width >> i).max(1),
                    (header.height >> i).max(1)
                ));
            }
        }
    }
    // Missing parts only when this origin ships part of the
    // chain and no origin in the mod supplies the part.
    if !chain.parts.is_empty() {
        let missing: Vec<u32> = (1..=expected_parts)
            .filter(|n| {
                !chain.parts.contains_key(n)
                    && !shipped.contains(&(
                        base_lower.to_owned(),
                        format!(".{n}{}", if alpha { "a" } else { "" }),
                    ))
            })
            .collect();
        if !missing.is_empty() {
            let listed: Vec<String> = missing
                .iter()
                .take(8)
                .map(|n| format!(".{n}{}", if alpha { "a" } else { "" }))
                .collect();
            problems.push(format!(
                "missing {label}part(s) {}{}",
                listed.join(", "),
                if missing.len() > 8 {
                    format!(" and {} more", missing.len() - 8)
                } else {
                    String::new()
                }
            ));
        }
    }
    problems
}
