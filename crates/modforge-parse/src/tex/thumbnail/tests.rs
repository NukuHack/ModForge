use super::*;
use crate::tex::codec::{encode_dds, Target};
use crate::tex::set::split_parts;

fn gradient_dds(size: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            rgba.extend_from_slice(&[(x * 255 / size) as u8, (y * 255 / size) as u8, 128, 255]);
        }
    }
    encode_dds(&rgba, size, size, Target::Bc3, true).expect("encode")
}

#[test]
fn thumbnail_from_complete_dds_is_small_mip() {
    let dds = gradient_dds(512);
    let thumb = decode_thumbnail_dds(&dds, false, 48).expect("thumb");
    assert!(thumb.width <= 48 && thumb.height <= 48, "{thumb:?}");
    assert_eq!(
        thumb.pixels.len(),
        (thumb.width * thumb.height * 4) as usize
    );
}

#[test]
fn thumbnail_from_split_main_alone() {
    // The main part holds only the ≤64 mips; the larger
    // parts are never read for a list thumbnail.
    let dds = gradient_dds(512);
    let parts = split_parts(&dds, false).expect("split");
    assert!(parts.len() > 2, "512px set splits: {}", parts.len());
    let main = &parts[0].1;
    assert!(main.len() < dds.len() / 4, "main is the small tail");
    let thumb = decode_thumbnail_dds(main, false, 48).expect("thumb from main");
    assert!(thumb.width <= 48 && thumb.height <= 48, "{thumb:?}");
    // Same pixels as the complete-DDS thumbnail (same mip).
    let whole = decode_thumbnail_dds(&dds, false, 48).expect("whole thumb");
    assert_eq!(thumb.pixels, whole.pixels);
}

#[test]
fn thumbnail_alpha_main_trimmed_magic() {
    let dds = gradient_dds(256);
    let parts = split_parts(&dds, true).expect("split alpha");
    let thumb = decode_thumbnail_dds(&parts[0].1, true, 32).expect("alpha thumb");
    assert!(thumb.width <= 32);
}

#[test]
fn downscale_box_average() {
    let img = Rgba {
        width: 4,
        height: 4,
        pixels: (0..16).flat_map(|i| [i * 16, 0, 0, 255]).collect(),
    };
    let small = downscale(img, 2);
    assert_eq!((small.width, small.height), (2, 2));
    // Top-left 2x2 average of 0,16,64,80 = 40.
    assert_eq!(small.pixels[0], 40);
}

#[test]
fn cache_bounded_under_synthetic_scroll() {
    // Measured synthetic: 5,000 thumbnails scrolled past a
    // 128-entry / 1 MiB cache (48x48 RGBA = 9,216 B each).
    // The bound, not the timing, is the assertion; the
    // elapsed print is the measurement record.
    let started = std::time::Instant::now();
    let mut cache: LruCache<String, Vec<u8>> = LruCache::new(128, 1024 * 1024);
    for i in 0..5_000 {
        let key = format!("tex{i}.dds");
        if cache.get_mut(&key).is_none() {
            assert!(cache.insert(key, vec![0u8; 48 * 48 * 4], 48 * 48 * 4));
        }
        assert!(cache.len() <= 128);
        assert!(cache.bytes() <= 1024 * 1024);
    }
    eprintln!(
        "thumbnail cache synthetic: 5000 inserts, {} entries, {} bytes, {} evictions in {:?}",
        cache.len(),
        cache.bytes(),
        cache.evictions,
        started.elapsed()
    );
    // Byte budget binds first: 113 x 9,216 B in 1 MiB.
    assert_eq!(cache.len(), 113);
    assert_eq!(cache.evictions, 5_000 - 113);
    // LRU: touching the oldest survivor keeps it.
    let oldest = format!("tex{}.dds", 5_000 - 113);
    assert!(cache.get_mut(&oldest).is_some());
    assert!(cache.insert("new.dds".into(), vec![0u8; 16], 16));
    assert!(cache.contains(&oldest));
    // Oversize value refused, cache intact.
    assert!(!cache.insert("huge.dds".into(), vec![0u8; 8], 2 * 1024 * 1024));
    assert!(cache.contains(&oldest));
}

/// Gradient DDS with a chosen alpha (0 = gloss-style).
fn gradient_dds_alpha(size: u32, alpha: u8, target: Target) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            rgba.extend_from_slice(&[(x * 255 / size) as u8, (y * 255 / size) as u8, 200, alpha]);
        }
    }
    encode_dds(&rgba, size, size, target, true).expect("encode")
}

fn block_bytes(target: Target) -> usize {
    match target {
        Target::Bc1 | Target::Bc4 => 8,
        Target::Rgba8 => 0,
        _ => 16,
    }
}

/// Split-set main part by hand: header declaring `keep`
/// mips (an incomplete chain when `keep` is below the
/// full count) plus only the tail from `tail_start`
/// down — the shape whose tail start the thumbnail must
/// derive, not assume.
fn main_part(dds: &[u8], size: u32, keep: u32, target: Target, tail_start: u32) -> Vec<u8> {
    let hl = if &dds[84..88] == b"DX10" { 148 } else { 128 };
    let block = block_bytes(target);
    let mip_size = |m: u32| {
        let w = (size >> m).max(1) as usize;
        if block == 0 {
            w * w * 4
        } else {
            w.div_ceil(4) * w.div_ceil(4) * block
        }
    };
    let offset: usize = (0..tail_start).map(mip_size).sum();
    let total: usize = (0..keep).map(mip_size).sum();
    let mut out = dds[..hl].to_vec();
    out[28..32].copy_from_slice(&keep.to_le_bytes());
    out.extend_from_slice(&dds[hl + offset..hl + total]);
    out
}

/// Non-black as the list renders it: opaque alpha and
/// premultiplied RGB well above black on every channel
/// the gradient paints.
fn assert_non_black(thumb: &Rgba, what: &str) {
    let n = u64::from((thumb.width * thumb.height).max(1));
    let mut premul = [0u64; 3];
    for px in thumb.pixels.as_chunks::<4>().0 {
        assert_eq!(px[3], 255, "{what}: thumbnail alpha must be opaque");
        for (slot, &value) in premul.iter_mut().zip(&px[..3]) {
            *slot += u64::from(value) * u64::from(px[3]) / 255;
        }
    }
    let mean = [premul[0] / n, premul[1] / n, premul[2] / n];
    assert!(
        mean.iter().all(|&v| v > 60),
        "{what}: premultiplied mean {mean:?} is (near) black"
    );
}

#[test]
fn thumbnail_main_tail_start_is_derived_not_assumed() {
    // 1024 BC7, chain stops at 9 of 11 levels; the
    // <=64px mip is level 4. Whatever mip the main part's
    // tail actually starts at — 128px, 64px, 32px or
    // 16px — the thumbnail must decode non-black pixels
    // instead of erroring into the black placeholder
    // (tail below 64px) or decoding the wrong mip's
    // bytes as 64x64 (tail above it).
    let dds = gradient_dds_alpha(1024, 255, Target::Bc7);
    let whole = decode_thumbnail_dds(&main_part(&dds, 1024, 9, Target::Bc7, 0), false, 48)
        .expect("complete 9/11 thumb");
    assert_non_black(&whole, "complete 9/11");
    for tail_start in 3..=6 {
        let main = main_part(&dds, 1024, 9, Target::Bc7, tail_start);
        let thumb = decode_thumbnail_dds(&main, false, 48)
            .unwrap_or_else(|e| panic!("tail_start {tail_start}: {e}"));
        assert_non_black(&thumb, &format!("9/11 tail_start {tail_start}"));
        if tail_start <= 4 {
            // Same chosen mip as the complete file.
            assert_eq!(
                thumb.pixels, whole.pixels,
                "tail_start {tail_start} decodes the chosen mip"
            );
        } else {
            // Tail's first mip is the thumbnail (32/16px,
            // never upscaled past it).
            assert_eq!(thumb.width, 1024 >> tail_start);
        }
    }
}

#[test]
fn thumbnail_incomplete_small_chain_and_gloss_alpha() {
    // 4 of 6 levels (32px down to 4px): main is the
    // whole file, chosen mip is level 0.
    let dds = gradient_dds_alpha(32, 255, Target::Bc7);
    let main = main_part(&dds, 32, 4, Target::Bc7, 0);
    let thumb = decode_thumbnail_dds(&main, false, 48).expect("4/6 thumb");
    assert_eq!((thumb.width, thumb.height), (32, 32));
    assert_non_black(&thumb, "4/6");

    // Gloss alpha: RGB painted, alpha 0 everywhere. The
    // list premultiplies, so the thumbnail must come
    // back opaque or the row renders black.
    let dds = gradient_dds_alpha(1024, 0, Target::Bc7);
    for tail_start in [4, 5] {
        let main = main_part(&dds, 1024, 9, Target::Bc7, tail_start);
        let thumb = decode_thumbnail_dds(&main, false, 48)
            .unwrap_or_else(|e| panic!("gloss tail_start {tail_start}: {e}"));
        assert_non_black(&thumb, &format!("gloss alpha tail_start {tail_start}"));
    }
    // Same for a complete file and a BC5 normal map
    // whose tail starts below the chosen mip.
    let thumb = decode_thumbnail_dds(&dds, false, 48).expect("gloss complete thumb");
    assert_non_black(&thumb, "gloss complete");
    let dds = gradient_dds_alpha(512, 255, Target::Bc5);
    let main = main_part(&dds, 512, 8, Target::Bc5, 4);
    let thumb = decode_thumbnail_dds(&main, false, 48).expect("bc5 thumb");
    assert_eq!(thumb.width, 32);
    assert!(
        thumb
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|px| px[3] == 255),
        "bc5 thumbnail opaque"
    );
    let mean_r: u64 = thumb
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| u64::from(px[0]))
        .sum::<u64>()
        / u64::from(thumb.width * thumb.height);
    assert!(mean_r > 60, "bc5 thumbnail non-black, mean R {mean_r}");
}
