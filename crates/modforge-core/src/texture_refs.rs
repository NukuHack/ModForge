//! Reverse texture references: which item rows and materials
//! use a given texture (the back-link half of the Browser
//! relations; forward links are item `IconId` / `.dds` values
//! and material texture files jumping to Browser Textures).
//!
//! Matching mirrors how the game resolves the references:
//! an icon id is a bare stem (`boarRumpCooked`) matched
//! case-insensitively against the texture file stem in any
//! folder, while a path reference (material `File=`, a
//! `.dds`-valued attribute) must be path-compatible with the
//! texture's inner path — equal, or one a `/`-suffix of the
//! other, because material refs omit pak prefixes the inner
//! path carries (and vice versa). Extensions are not part of
//! identity: a material referencing `white_diff.tif` uses the
//! shipped `white_diff.dds` (split parts included), so
//! `.dds`/`.tif`/`.tiff` and split-DDS part suffixes are
//! stripped before comparing.
//!
//! The index buckets referrers by normalized stem, so a
//! lookup touches only same-stem candidates (usually a
//! handful; a `black`/`white` default can be more) and
//! filters those by path compatibility — never a scan of
//! every row per selection or per frame. Building scans the
//! loaded pools once per data generation; the GUI caches it
//! keyed by generation + source, like the relation index.

use crate::material::MaterialFile;
use crate::model::{AttrValue, ModItem};

/// Attribute names whose value is an icon reference. One
/// home for the forward rule (GUI `classify_attr_link`) and
/// the reverse index, so the two directions cannot drift:
/// a value is a texture reference iff its attribute is an
/// icon attribute or the value itself ends in `.dds`.
pub const ICON_ATTRS: &[&str] = &["IconId", "icon_id", "Icon", "icon"];

/// Whether an item attribute value references a texture
/// (the forward-link rule; see [`ICON_ATTRS`]).
#[must_use]
pub fn is_texture_ref_attr(name: &str, value: &str) -> bool {
    ICON_ATTRS.contains(&name) || crate::util::ends_with_ignore_case(value.trim(), ".dds")
}

/// Texture references of one item row: `(attribute, value)`
/// for every icon / `.dds`-valued attribute with a non-empty
/// plain-string value. STORM rows carry no attributes here
/// (their XML body is not scanned), so they never appear.
pub fn item_texture_refs(item: &ModItem) -> impl Iterator<Item = (&'static str, &str)> {
    item.attributes()
        .iter()
        .filter_map(|attr| match &attr.value {
            AttrValue::Str(v) | AttrValue::Uuid(v)
                if !v.trim().is_empty() && is_texture_ref_attr(attr.name, v) =>
            {
                Some((attr.name, v.as_str()))
            }
            _ => None,
        })
}

/// Texture references of one material file:
/// `(sub-material name, map, file)` per `<Texture>`, root
/// material first (`None` name). Empty `File=` is skipped.
pub fn material_texture_refs(
    file: &MaterialFile,
) -> impl Iterator<Item = (Option<&str>, Option<&str>, &str)> {
    file.materials().enumerate().flat_map(|(index, material)| {
        // Root is named by its file; a `Name=` on it is not
        // a sub-material name.
        let name = (index > 0).then(|| material.name()).flatten();
        material.textures().filter_map(move |texture| {
            texture
                .file()
                .filter(|file| !file.trim().is_empty())
                .map(|file| (name, texture.map(), file))
        })
    })
}

/// Normalized identity of a texture reference or a texture
/// inner path: lowercase, `/` separators, no leading `./`,
/// no texture extension or split-DDS part suffix. `path` is
/// the full normalized path when the reference carried a
/// folder; a bare icon stem has `path: None` and matches
/// that stem in any folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureRefKey {
    pub stem: String,
    pub path: Option<String>,
}

/// Normalize a reference value (`IconId`, `.dds` attribute
/// value, material `File=`). `None` when nothing usable
/// remains (empty, or only an extension).
#[must_use]
pub fn texture_ref_key(value: &str) -> Option<TextureRefKey> {
    let normalized = normalize_texture_path(value)?;
    // A bare icon stem is the whole normalized string:
    // move it instead of cloning it into `stem` and
    // dropping the original (the common icon case).
    match normalized.rfind('/') {
        Some(slash) => {
            let stem = normalized[slash + 1..].to_owned();
            (!stem.is_empty()).then_some(TextureRefKey {
                stem,
                path: Some(normalized),
            })
        }
        None => (!normalized.is_empty()).then_some(TextureRefKey {
            stem: normalized,
            path: None,
        }),
    }
}

/// Normalize a texture's inner path for lookup; the path is
/// always present (a root-level texture's path is its stem).
#[must_use]
pub fn texture_inner_key(inner: &str) -> TextureRefKey {
    match texture_ref_key(inner) {
        Some(key) => TextureRefKey {
            path: Some(key.path.unwrap_or_else(|| key.stem.clone())),
            stem: key.stem,
        },
        None => TextureRefKey {
            stem: String::new(),
            path: Some(String::new()),
        },
    }
}

fn normalize_texture_path(value: &str) -> Option<String> {
    let trimmed = value.trim();
    // One allocation: ASCII (nearly every reference)
    // lowercases and separator-normalizes in a single
    // pass — ASCII lowercase is the full Unicode fold
    // there. Non-ASCII keeps the general path.
    let mut path: String = if trimmed.is_ascii() {
        trimmed
            .bytes()
            .map(|b| match b {
                b'\\' => '/',
                _ => b.to_ascii_lowercase() as char,
            })
            .collect()
    } else {
        trimmed.replace('\\', "/").to_lowercase()
    };
    while path.starts_with("./") {
        path.drain(..2);
    }
    let inner = path.trim_start_matches('/').trim_end_matches('/');
    if inner.is_empty() {
        return None;
    }
    // Split-DDS part (`foo.dds.1`, `foo.dds.a`) names the
    // same texture as its main `foo.dds`.
    let base = crate::files::split_dds_base_ref(inner).unwrap_or(inner);
    let stem = [".dds", ".tiff", ".tif"]
        .iter()
        .find_map(|ext| base.strip_suffix(ext))
        .unwrap_or(base);
    if stem.is_empty() {
        None
    } else if stem.len() == path.len() {
        // Nothing was stripped: the normalized string is
        // already the answer, no second copy.
        Some(path)
    } else {
        Some(stem.to_owned())
    }
}

/// Path compatibility between a reference path and a
/// texture inner path (both normalized): equal, or one a
/// whole-segment suffix of the other. Same stem in a
/// different folder is a different texture and must not
/// claim the reference.
fn paths_compatible(reference: &str, inner: &str) -> bool {
    reference == inner
        || inner
            .strip_suffix(reference)
            .is_some_and(|prefix| prefix.ends_with('/'))
        || reference
            .strip_suffix(inner)
            .is_some_and(|prefix| prefix.ends_with('/'))
}

/// Reverse index: normalized stem -> referrers, each with
/// its reference path (`None` = bare icon stem, matches any
/// folder). `R` is the caller's referrer identity (pool
/// position, entry index, …); the index owns no row data.
#[derive(Debug)]
pub struct TextureRefIndex<R> {
    by_stem: crate::util::FastIndexMap<String, Vec<(Option<String>, R)>>,
    refs: usize,
}

impl<R> Default for TextureRefIndex<R> {
    fn default() -> Self {
        TextureRefIndex {
            by_stem: crate::util::FastIndexMap::default(),
            refs: 0,
        }
    }
}

impl<R> TextureRefIndex<R> {
    pub fn build(rows: impl IntoIterator<Item = (TextureRefKey, R)>) -> TextureRefIndex<R> {
        let mut index = TextureRefIndex::default();
        for (key, referrer) in rows {
            index.refs += 1;
            index
                .by_stem
                .entry(key.stem)
                .or_default()
                .push((key.path, referrer));
        }
        index
    }

    /// Referrers of the texture at `inner`, in build order.
    /// Only the same-stem bucket is touched, then filtered
    /// by path compatibility.
    #[must_use]
    pub fn referrers(&self, inner: &str) -> Vec<&R> {
        self.referrers_capped(inner, usize::MAX).1
    }

    /// Referrers of the texture at `inner`, capped at
    /// `cap` rows, with the exact total: a default
    /// texture can have thousands of referrers and the
    /// detail pane renders a capped list per frame, so
    /// collecting every referrer just to count and
    /// truncate was per-frame waste. Build order kept.
    #[must_use]
    pub fn referrers_capped(&self, inner: &str, cap: usize) -> (usize, Vec<&R>) {
        // Normalize once and look the stem up as a slice
        // of it: `texture_inner_key` would clone the stem
        // out of the path just for this lookup (per frame
        // in the Textures detail). A path normalizing to
        // nothing — or to a trailing slash, whose stem is
        // empty — is the empty key, as before.
        let path = normalize_texture_path(inner)
            .filter(|path| !path.ends_with('/'))
            .unwrap_or_default();
        let stem = path.rsplit('/').next().unwrap_or(&path);
        let Some(bucket) = self.by_stem.get(stem) else {
            return (0, Vec::new());
        };
        let mut total = 0;
        let mut out = Vec::new();
        for (ref_path, referrer) in bucket {
            if ref_path
                .as_deref()
                .is_none_or(|ref_path| paths_compatible(ref_path, &path))
            {
                total += 1;
                if out.len() < cap {
                    out.push(referrer);
                }
            }
        }
        (total, out)
    }

    /// Total indexed references (all stems).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.refs
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.refs == 0
    }
}

/// Run one extraction over `items` in parallel chunks at
/// base-game scale (order preserved), inline below the
/// threshold where threads cost more than the scan. One
/// home for the chunking the item and material
/// extractions share.
fn parallel_extract<T: Sync, R: Send>(items: &[T], extract: fn(&[T], usize) -> Vec<R>) -> Vec<R> {
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(items.len().max(1));
    if threads <= 1 || items.len() < 4096 {
        return extract(items, 0);
    }
    let chunk_size = items.len().div_ceil(threads);
    std::thread::scope(|scope| {
        #[allow(clippy::needless_collect, reason = "spawn all chunks before joining")]
        let handles: Vec<_> = items
            .chunks(chunk_size)
            .enumerate()
            .map(|(chunk, part)| scope.spawn(move || extract(part, chunk * chunk_size)))
            .collect();
        handles
            .into_iter()
            .flat_map(crate::util::join_worker)
            .collect()
    })
}

/// Extract every item texture reference of a pool as
/// `(row index, attribute, key)`, scanning in parallel
/// chunks at base-game scale (order preserved). Only
/// matching rows allocate; the scan itself is one cheap
/// attribute-name / `.dds`-suffix check per attribute.
#[must_use]
pub fn extract_item_texture_refs(items: &[ModItem]) -> Vec<(usize, &'static str, TextureRefKey)> {
    fn extract(items: &[ModItem], offset: usize) -> Vec<(usize, &'static str, TextureRefKey)> {
        let mut out = Vec::new();
        for (index, item) in items.iter().enumerate() {
            for (attr, value) in item_texture_refs(item) {
                if let Some(key) = texture_ref_key(value) {
                    out.push((offset + index, attr, key));
                }
            }
        }
        out
    }
    parallel_extract(items, extract)
}

/// Extract every material texture reference as
/// `(file index, sub-material name, map, key)`, scanning
/// in parallel chunks at base-game scale (order
/// preserved). Exact duplicates within one file (same
/// sub-material, map and target repeated) collapse to
/// one reference.
#[must_use]
pub fn extract_material_texture_refs(
    files: &[&MaterialFile],
) -> Vec<(usize, Option<String>, Option<String>, TextureRefKey)> {
    fn extract(
        files: &[&MaterialFile],
        offset: usize,
    ) -> Vec<(usize, Option<String>, Option<String>, TextureRefKey)> {
        let mut out: Vec<(usize, Option<String>, Option<String>, TextureRefKey)> = Vec::new();
        for (index, file) in files.iter().enumerate() {
            let start = out.len();
            for (name, map, target) in material_texture_refs(file) {
                let Some(key) = texture_ref_key(target) else {
                    continue;
                };
                // Duplicate check on borrowed fields first:
                // building the owned row just to compare
                // allocated the name/map copies it then
                // threw away for every exact repeat.
                let duplicate = out[start..].iter().any(|(i, n, m, k)| {
                    *i == offset + index && n.as_deref() == name && m.as_deref() == map && *k == key
                });
                if !duplicate {
                    out.push((
                        offset + index,
                        name.map(str::to_owned),
                        map.map(str::to_owned),
                        key,
                    ));
                }
            }
        }
        out
    }
    parallel_extract(files, extract)
}

#[cfg(test)]
mod tests;
