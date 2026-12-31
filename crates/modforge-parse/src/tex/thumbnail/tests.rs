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
