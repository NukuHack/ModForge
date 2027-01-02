//! DDS list thumbnails: smallest-mip decode + bounded
//! multi-entry cache.
//!
//! A list row never decodes full resolution: the decode
//! picks the first mip whose larger dimension is ≤64 and
//! decodes that one mip from the main part alone — the
//! `.1..N` larger mips are never read — then
//! box-downscales to the row size. Where the main part's
//! tail actually starts is derived from its payload size
//! (the suffix of the declared chain it matches), never
//! assumed: a main holding only ≤32px mips, or one still
//! holding a 128px mip, decodes the right mip either
//! way. Off-screen rows decode nothing: the GUI only
//! asks for visible rows, on a worker.
//!
//! Thumbnails are opaque RGB: a diffuse's alpha channel
//! is gloss data (often 0), not transparency, and
//! premultiplying it in the list would render the row
//! black. The detail preview over its checkerboard
//! remains the honest alpha view.
//!
//! The cache is bounded by entries *and* bytes with LRU
//! eviction; synthetic measurement (tests) pins the bound
//! under a 5,000-entry scroll so it earns its RAM before
//! real Data does.

use crate::tex::codec::{decode_dds_mip_obj, Rgba};
use crate::tex::kcd::header_len;
use crate::tex::set::parse_header;
use crate::tex::{Result, TexError};
use rusty_dds::{Dds, DdsView};
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

/// Largest mip dimension a thumbnail decode touches.
pub const THUMB_MIP_MAX: u32 = 64;

/// Decode a thumbnail from a complete DDS or a split
/// set's main part alone (`trimmed_magic` for `.dds.a`).
/// Result's larger dimension is ≤ `max_dim` (never
/// upscaled) and its alpha is opaque (module doc). Only
/// the chosen small mip is decoded.
pub fn decode_thumbnail_dds(bytes: &[u8], trimmed_magic: bool, max_dim: u32) -> Result<Rgba> {
    let owned;
    let bytes: &[u8] = if trimmed_magic {
        let mut v = Vec::with_capacity(bytes.len() + 4);
        v.extend_from_slice(b"DDS ");
        v.extend_from_slice(bytes);
        owned = v;
        &owned
    } else {
        bytes
    };
    let view = DdsView::parse(bytes)?;
    let mips = view.header.mip_map_count.unwrap_or(1).max(1);
    let (width, height) = (view.header.width, view.header.height);
    if width == 0 || height == 0 {
        return Err(TexError::msg("DDS has zero dimensions"));
    }
    // First mip at/below the thumbnail ceiling; the last
    // mip when the chain stops above it.
    let mut chosen = mips - 1;
    for mip in 0..mips {
        let (w, h) = mip_dims(width, height, mip);
        if w.max(h) <= THUMB_MIP_MAX {
            chosen = mip;
            break;
        }
    }
    let rgba = match decode_tail_mip(bytes, &view, mips, chosen) {
        Some(rgba) => rgba?,
        None => match decode_dds_mip_obj(&view, chosen) {
            Ok(rgba) => rgba,
            Err(complete_err) => {
                // Payload matches no chain tail (unknown
                // format, cubemap/array, trailing data):
                // last resort, re-head the payload as if
                // it started at the chosen mip — the old
                // assumption, kept only where size math
                // cannot judge. Errors stay errors, so the
                // row shows a placeholder, never garbage
                // presented as the texture.
                let hl = header_len(bytes)?;
                let tail = bytes.get(hl..).ok_or(complete_err)?;
                if tail.is_empty() {
                    return Err(TexError::msg("DDS main part has no mip payload"));
                }
                decode_reheaded(&view, width, height, mips, chosen, chosen, tail)?
            }
        },
    };
    let mut thumb = downscale(rgba, max_dim.max(1));
    make_opaque(&mut thumb);
    Ok(thumb)
}

/// Decode the chosen mip from a payload that is exactly
/// a tail of the declared chain — a complete file (tail
/// starts at mip 0) or a split main part (tail starts
/// wherever its payload size says: the larger mips ship
/// as `.1..N` and are absent by design, never read).
/// `None` = the payload matches no tail, so this path
/// cannot judge it. When the tail starts below the
/// chosen mip (main holds only ≤32px mips), the tail's
/// first mip is the thumbnail; when it starts above
/// (main still holds 128px), the chosen mip is decoded
/// from inside the tail.
fn decode_tail_mip(
    bytes: &[u8],
    view: &DdsView<'_>,
    mips: u32,
    chosen: u32,
) -> Option<Result<Rgba>> {
    let info = parse_header(bytes, bytes.len() as u64, false)?;
    // `expected_parts` is the count of larger mips shipped
    // as parts, i.e. the first mip present in this payload.
    let tail_start = info.expected_parts(bytes.len() as u64)?;
    if tail_start >= mips {
        return None; // empty tail: no mip payload at all
    }
    let hl = header_len(bytes).ok()?;
    let tail = bytes.get(hl..)?;
    if tail.is_empty() {
        return None;
    }
    let target = chosen.max(tail_start);
    Some(decode_reheaded(
        view,
        view.header.width,
        view.header.height,
        mips,
        tail_start,
        target,
        tail,
    ))
}

/// Re-head `tail` (mips `tail_start..mips` of a
/// `width`×`height` chain) as a DDS whose mip 0 is
/// `tail_start`, and decode mip `target` from it.
fn decode_reheaded(
    view: &DdsView<'_>,
    width: u32,
    height: u32,
    mips: u32,
    tail_start: u32,
    target: u32,
    tail: &[u8],
) -> Result<Rgba> {
    let (w, h) = mip_dims(width, height, tail_start);
    let mut header = view.header.clone();
    header.width = w;
    header.height = h;
    header.mip_map_count = Some(mips - tail_start);
    header.pitch = None;
    header.linear_size = None;
    let dds = Dds {
        header,
        header10: view.header10.clone(),
        data: tail.to_vec(),
    };
    decode_dds_mip_obj(&dds, target - tail_start)
}

/// Force alpha opaque: list thumbnails show RGB, and a
/// gloss/data alpha channel must not premultiply the row
/// to black (module doc). Raster thumbnails share this.
pub fn make_opaque(img: &mut Rgba) {
    for px in img.pixels.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
}

fn mip_dims(width: u32, height: u32, mip: u32) -> (u32, u32) {
    ((width >> mip).max(1), (height >> mip).max(1))
}

/// Box-average downscale so the larger dimension is
/// ≤ `max_dim`; already-small images pass through.
#[must_use]
pub fn downscale(img: Rgba, max_dim: u32) -> Rgba {
    let (w, h) = (img.width, img.height);
    if w.max(h) <= max_dim || w == 0 || h == 0 {
        return img;
    }
    let scale = f64::from(max_dim) / f64::from(w.max(h));
    let out_w = ((f64::from(w) * scale).round() as u32).max(1);
    let out_h = ((f64::from(h) * scale).round() as u32).max(1);
    let mut pixels = vec![0u8; (out_w * out_h * 4) as usize];
    for oy in 0..out_h {
        let y0 = oy * h / out_h;
        let y1 = ((oy + 1) * h / out_h).max(y0 + 1).min(h);
        for ox in 0..out_w {
            let x0 = ox * w / out_w;
            let x1 = ((ox + 1) * w / out_w).max(x0 + 1).min(w);
            let mut sum = [0u64; 4];
            let mut count = 0u64;
            for y in y0..y1 {
                for x in x0..x1 {
                    let at = ((y * w + x) * 4) as usize;
                    if let Some(px) = img.pixels.get(at..at + 4) {
                        for (slot, value) in sum.iter_mut().zip(px) {
                            *slot += u64::from(*value);
                        }
                        count += 1;
                    }
                }
            }
            let at = ((oy * out_w + ox) * 4) as usize;
            for (slot, total) in pixels[at..at + 4].iter_mut().zip(sum) {
                *slot = total.checked_div(count).unwrap_or(0) as u8;
            }
        }
    }
    Rgba {
        width: out_w,
        height: out_h,
        pixels,
    }
}

/// Bounded LRU cache: entry-count and byte budgets, LRU
/// eviction on insert, touch on get. `size_of` prices a
/// value; a value larger than the whole byte budget is
/// refused (returned to the caller by `insert` returning
/// false) rather than evicting everything for one entry.
impl<K, V> std::fmt::Debug for LruCache<K, V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LruCache")
            .field("len", &self.map.len())
            .field("bytes", &self.bytes)
            .field("evictions", &self.evictions)
            .finish_non_exhaustive()
    }
}

pub struct LruCache<K, V> {
    map: HashMap<K, (V, usize)>,
    order: VecDeque<K>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

impl<K: Eq + Hash + Clone, V> LruCache<K, V> {
    #[must_use]
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        LruCache {
            map: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            max_entries: max_entries.max(1),
            max_bytes,
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    #[must_use]
    pub const fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        if self.map.contains_key(key) {
            self.hits += 1;
            self.touch(key);
            self.map.get_mut(key).map(|(value, _)| value)
        } else {
            self.misses += 1;
            None
        }
    }

    #[must_use]
    pub fn contains(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    /// Look without touching LRU order (render paths hold
    /// only `&self`; recency updates on insert/landing).
    #[must_use]
    pub fn peek(&self, key: &K) -> Option<&V> {
        self.map.get(key).map(|(value, _)| value)
    }

    fn touch(&mut self, key: &K) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
            self.order.push_back(key.clone());
        }
    }

    /// Insert; evicts LRU entries until both budgets fit.
    /// False = value alone exceeds the byte budget.
    pub fn insert(&mut self, key: K, value: V, size: usize) -> bool {
        if size > self.max_bytes {
            return false;
        }
        if let Some((_, old_size)) = self.map.remove(&key) {
            self.bytes -= old_size;
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
        }
        while self.map.len() >= self.max_entries || self.bytes + size > self.max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((_, old_size)) = self.map.remove(&oldest) {
                self.bytes -= old_size;
                self.evictions += 1;
            }
        }
        self.bytes += size;
        self.order.push_back(key.clone());
        self.map.insert(key, (value, size));
        true
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.bytes = 0;
    }
}

#[cfg(test)]
mod tests;
