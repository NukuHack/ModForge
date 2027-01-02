//! Tests for `movie` header metadata: known-answer
//! headers built field by field, corrupt shapes named,
//! and fuzz-style truncation/flip sweeps that must never
//! panic.

use super::*;

fn gfx_body(width_twips: u32, height_twips: u32, fps_8_8: u16, frames: u16) -> Vec<u8> {
    // RECT: 5-bit field width, then xmin/xmax/ymin/ymax.
    let field_bits = 17usize;
    let mut bits: Vec<bool> = Vec::new();
    let mut push = |value: u32, count: usize| {
        for i in (0..count).rev() {
            bits.push((value >> i) & 1 == 1);
        }
    };
    push(field_bits as u32, 5);
    push(0, field_bits);
    push(width_twips, field_bits);
    push(0, field_bits);
    push(height_twips, field_bits);
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    let mut body: Vec<u8> = bits
        .chunks(8)
        .map(|chunk| chunk.iter().fold(0u8, |acc, b| (acc << 1) | u8::from(*b)))
        .collect();
    body.extend_from_slice(&fps_8_8.to_le_bytes());
    body.extend_from_slice(&frames.to_le_bytes());
    body
}

fn gfx_file(sig: [u8; 3], version: u8, body: &[u8], declared: u32) -> Vec<u8> {
    let mut file = sig.to_vec();
    file.push(version);
    file.extend_from_slice(&declared.to_le_bytes());
    file.extend_from_slice(body);
    file
}

#[test]
fn gfx_uncompressed_known_answer() {
    let body = gfx_body(38400, 21600, 30 << 8, 90);
    let file = gfx_file(*b"GFX", 10, &body, (8 + body.len()) as u32);
    let meta = movie_metadata("Libs/UI/hud.gfx", &file, file.len() as u64).unwrap();
    assert_eq!(meta.kind, MovieKind::Gfx);
    assert!(meta.problems.is_empty(), "{:?}", meta.problems);
    assert!(meta.lines[0].contains("Scaleform GFX"), "{:?}", meta.lines);
    assert!(meta.lines[0].contains("version 10"), "{:?}", meta.lines);
    assert!(
        meta.lines.iter().any(|l| l.contains("1920×1080")),
        "{:?}",
        meta.lines
    );
    assert!(
        meta.lines
            .iter()
            .any(|l| l.contains("30 fps") && l.contains("90 frame")),
        "{:?}",
        meta.lines
    );
    assert!(
        meta.lines.iter().any(|l| l.contains("duration 3.00 s")),
        "{:?}",
        meta.lines
    );
}

#[test]
fn gfx_compressed_inflates_header_only() {
    use std::io::Write as _;
    let body = gfx_body(16000, 9000, 24 << 8, 1);
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&body).unwrap();
    // A long tail proves only the head is needed.
    encoder.write_all(&vec![0u8; 100_000]).unwrap();
    let compressed = encoder.finish().unwrap();
    let declared = (8 + body.len() + 100_000) as u32;
    let file = gfx_file(*b"CFX", 10, &compressed, declared);
    let meta = movie_metadata("hud.GFX", &file[..64.min(file.len())], file.len() as u64).unwrap();
    assert!(meta.problems.is_empty(), "{:?}", meta.problems);
    assert!(
        meta.lines.iter().any(|l| l.contains("800×450")),
        "{:?}",
        meta.lines
    );
    assert!(
        meta.lines.iter().any(|l| l.contains("uncompressed length")),
        "{:?}",
        meta.lines
    );
}

#[test]
fn gfx_corrupt_shapes_are_named() {
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (b"NOPE....".to_vec(), "not GFX/CFX"),
        (b"GFX".to_vec(), "truncated header"),
        (gfx_file(*b"ZWS", 13, &[0; 16], 24), "LZMA"),
        (
            gfx_file(*b"FWS", 10, &gfx_body(2000, 2000, 256, 1), 999),
            "plain SWF signature",
        ),
        (
            gfx_file(*b"GFX", 10, &gfx_body(2000, 2000, 256, 1), 999),
            "declared length",
        ),
        (
            gfx_file(*b"CFX", 10, b"not zlib at all........", 100),
            "does not inflate",
        ),
        (gfx_file(*b"GFX", 10, &[0], 9), "field width 0"),
        (
            gfx_file(*b"GFX", 10, &[0xF8], 9),
            "stage rectangle runs past",
        ),
    ];
    for (file, needle) in cases {
        let meta = movie_metadata("x.gfx", &file, file.len() as u64).unwrap();
        assert!(
            meta.problems.iter().any(|p| p.contains(needle)),
            "{needle}: {:?}",
            meta.problems
        );
    }
    assert!(movie_metadata("x.dds", b"GFX.....", 8).is_none());
    assert!(is_movie_file("a/b.BK2") && is_movie_file("a.gfx") && !is_movie_file("a.gfx.bak"));
}

fn bk2_file() -> Vec<u8> {
    let frames = 240u32;
    let tracks = 2u32;
    let total = 44 + tracks * 12 + (frames + 1) * 4 + 5000;
    let mut file = Vec::new();
    file.extend_from_slice(b"KB2j");
    let mut push = |value: u32| file.extend_from_slice(&value.to_le_bytes());
    push(total - 8); // size minus 8
    push(frames);
    push(4096); // largest frame
    push(frames); // frames again
    push(1920);
    push(1080);
    push(30000); // fps dividend
    push(1001); // fps divider
    push(1 << 20); // alpha plane
    push(tracks);
    // Descriptor arrays, grouped: (unknown, channels),
    // (rate, flags), id.
    for channels in [2u16, 1] {
        file.extend_from_slice(&0u16.to_le_bytes());
        file.extend_from_slice(&channels.to_le_bytes());
    }
    for (rate, flags) in [(48000u16, (1u16 << 13) | (1 << 12)), (22050, 0)] {
        file.extend_from_slice(&rate.to_le_bytes());
        file.extend_from_slice(&flags.to_le_bytes());
    }
    for id in [1u32, 2] {
        file.extend_from_slice(&id.to_le_bytes());
    }
    file.resize(total as usize, 0);
    file
}

#[test]
fn bk2_known_answer() {
    let file = bk2_file();
    let meta = movie_metadata("Video/intro.bk2", &file, file.len() as u64).unwrap();
    assert_eq!(meta.kind, MovieKind::Bk2);
    assert!(meta.problems.is_empty(), "{:?}", meta.problems);
    let joined = meta.lines.join("\n");
    assert!(joined.contains("revision j"), "{joined}");
    assert!(joined.contains("1920×1080"), "{joined}");
    assert!(joined.contains("alpha plane"), "{joined}");
    assert!(joined.contains("240 frame(s)"), "{joined}");
    assert!(joined.contains("duration 8.01 s"), "{joined}");
    assert!(
        joined.contains("48000 Hz stereo Bink Audio DCT"),
        "{joined}"
    );
    assert!(joined.contains("22050 Hz mono Bink Audio FFT"), "{joined}");
    // Prefix-only read (validate) agrees on the header.
    let prefix = movie_metadata("intro.bk2", &file[..4096], file.len() as u64).unwrap();
    assert_eq!(prefix, meta);
}

#[test]
fn bk2_corrupt_shapes_are_named() {
    let good = bk2_file();
    let mut cases: Vec<(Vec<u8>, u64, &str)> = vec![
        (b"NOPE".to_vec(), 4, "not KB2"),
        (good[..20].to_vec(), 20, "truncated header"),
        (good.clone(), good.len() as u64 + 10, "declared length"),
    ];
    let mut bad_revision = good.clone();
    bad_revision[3] = b'z';
    cases.push((bad_revision, good.len() as u64, "unknown Bink 2 revision"));
    let mut bad_dims = good.clone();
    bad_dims[20..24].copy_from_slice(&0u32.to_le_bytes());
    cases.push((bad_dims, good.len() as u64, "dimensions 0×1080"));
    let mut bad_fps = good.clone();
    bad_fps[32..36].copy_from_slice(&0u32.to_le_bytes());
    cases.push((bad_fps, good.len() as u64, "frame rate"));
    let mut bad_tracks = good.clone();
    bad_tracks[40..44].copy_from_slice(&999u32.to_le_bytes());
    cases.push((bad_tracks, good.len() as u64, "audio track count 999"));
    let mut bad_frames = good.clone();
    bad_frames[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    cases.push((bad_frames, good.len() as u64, "frame index"));
    for (file, total, needle) in cases {
        let meta = movie_metadata("x.bk2", &file, total).unwrap();
        assert!(
            meta.problems.iter().any(|p| p.contains(needle)),
            "{needle}: {:?}",
            meta.problems
        );
    }
}

#[test]
fn movie_headers_never_panic_on_truncation_or_flips() {
    let body = gfx_body(38400, 21600, 30 << 8, 90);
    let gfx = gfx_file(*b"GFX", 10, &body, (8 + body.len()) as u32);
    let bk2 = bk2_file();
    for (name, file) in [("x.gfx", &gfx), ("x.bk2", &bk2)] {
        for len in 0..=file.len().min(300) {
            let _ = movie_metadata(name, &file[..len], len as u64);
            let _ = movie_metadata(name, &file[..len], file.len() as u64);
        }
        // Every header byte flipped to extremes.
        for i in 0..file.len().min(64) {
            for value in [0x00, 0xFF, 0x80] {
                let mut mutated = file.clone();
                mutated[i] = value;
                let _ = movie_metadata(name, &mutated, mutated.len() as u64);
            }
        }
        // Seeded garbage with a movie name.
        let mut state = 0x1234_5678u32;
        for _ in 0..200 {
            let garbage: Vec<u8> = (0..128)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 24) as u8
                })
                .collect();
            let _ = movie_metadata(name, &garbage, garbage.len() as u64);
        }
    }
}
