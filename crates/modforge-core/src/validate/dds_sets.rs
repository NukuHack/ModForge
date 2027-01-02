//! Split-DDS set consistency for the folder checker.
//!
//! The diagnosis itself is the typed set unit's
//! ([`crate::tex::set::diagnose_set`], shared with the
//! Textures preview and `tex info`); this module only
//! collects shipped members by (origin, base) from names,
//! sizes and header prefixes, and turns problems into
//! findings. [`OrphanPolicy::PartialOverrideOk`]: a partial
//! override of a vanilla texture (main without parts, parts
//! without a main, absent alpha companion, NPOT, short
//! declared chain) is legitimate and never flagged here.
//! Missing parts warn only when the author ships at least
//! one part of that chain and no other origin in the mod
//! supplies the part — the base game still may, hence a
//! warning with that caveat, never an error.

use super::{Collector, FindingKind, Origin};
pub(super) use crate::tex::set::ALPHA_PREFIX_BYTES;
use crate::tex::set::{diagnose_set, parse_header, part_kind, ChainInput, OrphanPolicy, PartKind};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default)]
struct DdsSet {
    colour: ChainInput,
    alpha: ChainInput,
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

/// Whether `inner` is an alpha companion main (`.dds.a`).
pub(super) fn is_alpha_dds(inner: &str) -> bool {
    matches!(part_kind(inner), Some((_, PartKind::AlphaMain)))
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
            let shipped = &self.shipped;
            let problems = diagnose_set(
                &set.colour,
                &set.alpha,
                OrphanPolicy::PartialOverrideOk,
                &|alpha, n| {
                    shipped.contains(&(
                        base_lower.clone(),
                        format!(".{n}{}", if alpha { "a" } else { "" }),
                    ))
                },
            );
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
                problems
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            );
        }
    }
}
