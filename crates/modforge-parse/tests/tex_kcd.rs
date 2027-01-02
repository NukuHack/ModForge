#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests may panic"
)]
use modforge_parse::tex::codec::{decode_dds, encode_dds, Target};
use modforge_parse::tex::convert::{convert, Options};
use rusty_dds::Dds;
use std::fs;
use std::path::{Path, PathBuf};
use tiff::decoder::{Decoder, DecodingResult};

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("mftex-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn gradient(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let mut v = Vec::new();
    for y in 0..h {
        for x in 0..w {
            v.extend_from_slice(&f(x, y));
        }
    }
    v
}

const fn block_bytes(t: Target) -> usize {
    match t {
        Target::Bc1 => 8,
        Target::Rgba8 => 0,
        _ => 16,
    }
}

/// Write `dds_bytes` as a KCD split set: main = header + `small` smallest mips, rest in `.1..N`.
fn write_split(
    dds_bytes: &[u8],
    t: Target,
    base: &Path,
    small: usize,
    trimmed_magic: bool,
    suffix_a: bool,
) {
    let dds = Dds::read(dds_bytes).unwrap();
    let hl = if dds_bytes[84..88] == *b"DX10" {
        148
    } else {
        128
    };
    let mips = dds.header.mip_map_count.unwrap_or(1) as usize;
    let mut sizes = Vec::new();
    for m in 0..mips {
        let (w, h, _) = dds.mip_dimensions(m as u32).unwrap();
        let (bw, bh) = (w.div_ceil(4) as usize, h.div_ceil(4) as usize);
        sizes.push(if t == Target::Rgba8 {
            (w * h * 4) as usize
        } else {
            bw * bh * block_bytes(t)
        });
    }
    let data = &dds_bytes[hl..];
    let mut offs = vec![0usize];
    for s in &sizes {
        offs.push(offs.last().unwrap() + s);
    }
    assert_eq!(*offs.last().unwrap(), data.len(), "test helper mip math");
    let first_small = mips - small;
    let mut main = dds_bytes[..hl].to_vec();
    main.extend_from_slice(&data[offs[first_small]..]);
    let main = if trimmed_magic {
        main[4..].to_vec()
    } else {
        main
    };
    let mut path = base.as_os_str().to_owned();
    if suffix_a {
        path.push(".a");
    }
    fs::write(PathBuf::from(&path), main).unwrap();
    // .1 = next larger than main, .2 = larger still ...
    for (n, m) in (0..first_small).rev().enumerate() {
        let mut p = base.as_os_str().to_owned();
        p.push(format!(".{}{}", n + 1, if suffix_a { "a" } else { "" }));
        fs::write(PathBuf::from(p), &data[offs[m]..offs[m + 1]]).unwrap();
    }
}

fn read_tiff_rgba8(p: &Path) -> (u32, u32, Vec<u8>) {
    let mut d = Decoder::new(fs::File::open(p).unwrap()).unwrap();
    let (w, h) = d.dimensions().unwrap();
    match d.read_image().unwrap() {
        DecodingResult::U8(v) => (w, h, v),
        _ => panic!("expected u8 tiff"),
    }
}

#[test]
fn split_bc7_roundtrip_matches_direct_decode() {
    let dir = tmp("bc7");
    let rgba = gradient(64, 64, |x, y| [(x * 4) as u8, (y * 4) as u8, 128, 255]);
    let full = encode_dds(&rgba, 64, 64, Target::Bc7, true).unwrap();
    let expected = decode_dds(&full).unwrap();
    let base = dir.join("rock_dif.dds");
    write_split(&full, Target::Bc7, &base, 3, false, false);
    assert!(dir.join("rock_dif.dds.4").exists());

    let out = convert(
        &base,
        &Options {
            save_raw_dds: true,
            output: modforge_parse::tex::convert::Output::Dir(dir.join("out")),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(out.len(), 2);
    let (w, h, px) = read_tiff_rgba8(&dir.join("out/rock_dif.tif"));
    assert_eq!((w, h), (64, 64));
    assert_eq!(px, expected.pixels);
    // raw dds must equal the originally encoded file, modulo nothing
    assert_eq!(fs::read(dir.join("out/rock_dif.dds")).unwrap(), full);
}

#[test]
fn missing_mip_file_is_an_error_not_garbage() {
    let dir = tmp("missing");
    let rgba = gradient(64, 64, |x, _| [x as u8, 0, 0, 255]);
    let full = encode_dds(&rgba, 64, 64, Target::Bc3, true).unwrap();
    let base = dir.join("a_dif.dds");
    write_split(&full, Target::Bc3, &base, 2, false, false);
    fs::remove_file(dir.join("a_dif.dds.2")).unwrap(); // chain now ends early
    let e = convert(&base, &Options::default()).unwrap_err().to_string();
    assert!(e.to_lowercase().contains("mip"), "{e}");
}

#[test]
fn alpha_companion_merge_and_separate() {
    let dir = tmp("alpha");
    let col = encode_dds(
        &gradient(32, 32, |_, _| [200, 100, 50, 255]),
        32,
        32,
        Target::Bc1,
        true,
    )
    .unwrap();
    let glo = encode_dds(
        &gradient(32, 32, |x, _| [(x * 8) as u8, 0, 0, 255]),
        32,
        32,
        Target::Bc1,
        true,
    )
    .unwrap();
    let base = dir.join("sword_dif.dds");
    write_split(&col, Target::Bc1, &base, 2, false, false);
    write_split(&glo, Target::Bc1, &base, 2, true, true); // `.a` has no DDS magic
    let expect_alpha = decode_dds(&glo).unwrap();

    convert(
        &base,
        &Options {
            output: modforge_parse::tex::convert::Output::Dir(dir.join("m")),
            ..Default::default()
        },
    )
    .unwrap();
    let (_, _, px) = read_tiff_rgba8(&dir.join("m/sword_dif.tif"));
    assert_eq!(px[3], expect_alpha.pixels[0]);
    assert_eq!(px[4 * 31 + 3], expect_alpha.pixels[4 * 31]);

    let files = convert(
        &base,
        &Options {
            separate_gloss: true,
            output: modforge_parse::tex::convert::Output::Dir(dir.join("s")),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(files.iter().any(|f| f.ends_with("sword_dif_alpha.tif")));
    let (_, _, px) = read_tiff_rgba8(&dir.join("s/sword_dif.tif"));
    assert_eq!(px[3], 255, "colour alpha untouched when gloss is separate");
}

#[test]
fn normal_map_is_float_tiff_with_reconstructed_z() {
    let dir = tmp("nrm");
    let nrm = encode_dds(
        &gradient(16, 16, |_, _| [128, 128, 255, 255]),
        16,
        16,
        Target::Bc5,
        false,
    )
    .unwrap();
    let base = dir.join("skin_nrm.dds");
    fs::write(&base, &nrm).unwrap();
    convert(&base, &Options::default()).unwrap();
    let mut d = Decoder::new(fs::File::open(dir.join("skin_nrm.tif")).unwrap()).unwrap();
    match d.read_image().unwrap() {
        DecodingResult::F32(v) => {
            assert_eq!(v.len(), 16 * 16 * 4);
            assert!((v[3] - 1.0).abs() < 1e-6);
            assert!(v.iter().all(|x| x.is_finite()));
        }
        _ => panic!("expected f32 tiff"),
    }
}

#[test]
fn id_map_stays_bit_exact_and_sources_are_deleted() {
    let dir = tmp("id");
    let rgba = gradient(16, 16, |x, y| [(x * 16) as u8, (y * 16) as u8, 7, 255]);
    let full = encode_dds(&rgba, 16, 16, Target::Rgba8, true).unwrap();
    let base = dir.join("body_id.dds");
    write_split(&full, Target::Rgba8, &base, 2, false, false);
    convert(
        &base,
        &Options {
            delete_sources: true,
            ..Default::default()
        },
    )
    .unwrap();
    let (_, _, px) = read_tiff_rgba8(&dir.join("body_id.tif"));
    assert_eq!(px, rgba);
    assert!(!base.exists() && !dir.join("body_id.dds.1").exists());
}

#[test]
fn encode_decode_icon_roundtrip_is_close() {
    let rgba = gradient(64, 64, |x, y| {
        [(x * 4) as u8, (y * 4) as u8, ((x + y) * 2) as u8, 255]
    });
    for t in [Target::Bc1, Target::Bc3, Target::Bc7, Target::Rgba8] {
        let d = decode_dds(&encode_dds(&rgba, 64, 64, t, false).unwrap()).unwrap();
        assert_eq!((d.width, d.height), (64, 64));
        let maxdiff = rgba
            .iter()
            .zip(&d.pixels)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(maxdiff < 40, "{t:?} maxdiff {maxdiff}");
    }
}

#[test]
fn garbage_and_bad_args_do_not_panic() {
    decode_dds(b"definitely not a dds").unwrap_err();
    decode_dds(&[]).unwrap_err();
    encode_dds(&[0; 12], 4, 4, Target::Bc7, false).unwrap_err();
    encode_dds(&[], 0, 0, Target::Bc7, false).unwrap_err();
}

#[test]
fn batch_mirrors_folders_and_reports_each_failure() {
    use modforge_parse::tex::convert::batch;
    let dir = tmp("batch");
    let rgba = gradient(32, 32, |x, y| [(x * 8) as u8, (y * 8) as u8, 9, 255]);
    let full = encode_dds(&rgba, 32, 32, Target::Bc7, true).unwrap();
    fs::create_dir_all(dir.join("in/sub")).unwrap();
    fs::write(dir.join("in/top_dif.dds"), &full).unwrap();
    fs::write(dir.join("in/sub/deep_dif.dds"), &full).unwrap();
    fs::write(dir.join("in/bad_dif.dds"), b"nope").unwrap();
    fs::write(dir.join("in/readme.txt"), b"ignored").unwrap();
    let res = batch(
        &dir.join("in"),
        Some(&dir.join("out")),
        &Options::default(),
        true,
    )
    .unwrap();
    assert_eq!(res.len(), 3);
    assert_eq!(res.iter().filter(|(_, r)| r.is_err()).count(), 1);
    assert!(dir.join("out/top_dif.tif").exists());
    assert!(dir.join("out/sub/deep_dif.tif").exists());
    // non-recursive skips sub-folders; empty folder is an error, not a silent success
    let flat = batch(&dir.join("in"), None, &Options::default(), false).unwrap();
    assert_eq!(flat.len(), 2);
    fs::create_dir_all(dir.join("empty")).unwrap();
    batch(&dir.join("empty"), None, &Options::default(), true).unwrap_err();
}

#[test]
fn export_png_and_import_round_trip() {
    use modforge_parse::tex::convert::{import, import_batch, ImageFormat};
    let dir = tmp("import");
    // a diffuse PNG with a gloss alpha channel imports to a split set
    let rgba = gradient(128, 128, |x, y| {
        [(x * 2) as u8, (y * 2) as u8, 64, (x * 2) as u8]
    });
    let img = image::RgbaImage::from_raw(128, 128, rgba).unwrap();
    fs::create_dir_all(dir.join("in")).unwrap();
    img.save(dir.join("in/rock_dif.png")).unwrap();
    let written = import(
        &dir.join("in/rock_dif.png"),
        &Options {
            output: modforge_parse::tex::convert::Output::Dir(dir.join("out")),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(dir.join("out/rock_dif.dds").exists());
    assert!(dir.join("out/rock_dif.dds.1").exists(), "128px splits");
    assert!(dir.join("out/rock_dif.dds.a").exists(), "alpha companion");
    assert!(written.len() >= 3);
    // and exports back to PNG with the gloss merged into alpha
    let files = convert(
        &dir.join("out/rock_dif.dds"),
        &Options {
            format: ImageFormat::Png,
            output: modforge_parse::tex::convert::Output::Dir(dir.join("back")),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(files.iter().any(|f| f.ends_with("rock_dif.png")));
    let back = image::open(dir.join("back/rock_dif.png"))
        .unwrap()
        .to_rgba8();
    assert_eq!(back.dimensions(), (128, 128));
    assert!(back.get_pixel(120, 0)[3] > 200, "gloss alpha survived");
    assert!(back.get_pixel(2, 0)[3] < 60);
    // batch import skips _alpha companions
    fs::write(dir.join("in/rock_dif_alpha.png"), b"junk").unwrap();
    let res = import_batch(
        &dir.join("in"),
        Some(&dir.join("out2")),
        &Options::default(),
        false,
    )
    .unwrap();
    assert_eq!(res.len(), 1);
    res[0].1.as_ref().unwrap();
}

#[test]
fn import_normal_float_tiff_unpacks_to_bc5() {
    use modforge_parse::tex::convert::import;
    let dir = tmp("import_nrm");
    // flat normal exported form: pack(0)=0.5^2.2 for x=y=0, pack(1)=1 for z
    let pack0 = 0.5f32.powf(2.2);
    let mut px = Vec::new();
    for _ in 0..64 * 64 {
        px.extend_from_slice(&[pack0, pack0, 1.0, 1.0]);
    }
    let path = dir.join("rock_ddna.tif");
    let f = fs::File::create(&path).unwrap();
    let mut enc = tiff::encoder::TiffEncoder::new(f).unwrap();
    enc.write_image::<tiff::encoder::colortype::RGBA32Float>(64, 64, &px)
        .unwrap();
    drop(enc);
    import(&path, &Options::default()).unwrap();
    let tex = modforge_parse::tex::kcd::load(&dir.join("rock_ddna.dds")).unwrap();
    assert_eq!(
        tex.color.get_dxgi_format(),
        Some(rusty_dds::DxgiFormat::BC5_UNorm)
    );
    let decoded = modforge_parse::tex::codec::decode_dds_obj(&tex.color).unwrap();
    assert!((i32::from(decoded.pixels[0]) - 128).abs() <= 2, "x ~ 0");
    assert!((i32::from(decoded.pixels[1]) - 128).abs() <= 2, "y ~ 0");
}

#[test]
fn assemble_parts_from_memory_matches_direct_decode() {
    // Browser Textures preview path: parts read out of a pak,
    // no sibling files for kcd::load to walk.
    let dir = tmp("assemble-parts");
    let rgba = gradient(64, 64, |x, y| [(x * 4) as u8, (y * 4) as u8, 64, 255]);
    let full = encode_dds(&rgba, 64, 64, Target::Bc3, true).unwrap();
    let expected = decode_dds(&full).unwrap();
    let base = dir.join("rock_dif.dds");
    write_split(&full, Target::Bc3, &base, 2, false, false);
    let main = fs::read(&base).unwrap();
    // Chunks largest first (.N .. .1), as collect_mips returns.
    let mut chunks = Vec::new();
    for n in (1..=63).rev() {
        let p = dir.join(format!("rock_dif.dds.{n}"));
        if p.exists() {
            chunks.push(fs::read(p).unwrap());
        }
    }
    assert!(!chunks.is_empty(), "split fixture has mip parts");
    let dds = modforge_parse::tex::kcd::assemble_parts(main, false, &chunks).unwrap();
    let decoded = modforge_parse::tex::codec::decode_dds_obj(&dds).unwrap();
    assert_eq!((decoded.width, decoded.height), (64, 64));
    assert_eq!(decoded.pixels, expected.pixels);
}

#[test]
fn export_tga_and_import_tga_jpeg() {
    use modforge_parse::tex::convert::{collect_import_inputs, import, ImageFormat};
    let dir = tmp("tga");
    let rgba = gradient(64, 64, |x, y| [(x * 4) as u8, (y * 4) as u8, 32, 255]);
    let full = encode_dds(&rgba, 64, 64, Target::Bc7, true).unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("rock_dif.dds"), &full).unwrap();
    let files = convert(
        &dir.join("rock_dif.dds"),
        &Options {
            format: ImageFormat::Tga,
            output: modforge_parse::tex::convert::Output::Dir(dir.join("out")),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(files.iter().any(|f| f.ends_with("rock_dif.tga")));
    let back = image::open(dir.join("out/rock_dif.tga"))
        .unwrap()
        .to_rgba8();
    assert_eq!(back.dimensions(), (64, 64));

    // TGA (no magic bytes) and JPEG import through the same path.
    let img = image::RgbaImage::from_raw(64, 64, rgba).unwrap();
    img.save(dir.join("wall_dif.tga")).unwrap();
    image::DynamicImage::ImageRgba8(img)
        .to_rgb8()
        .save(dir.join("floor_dif.jpg"))
        .unwrap();
    for name in ["wall_dif.tga", "floor_dif.jpg"] {
        let written = import(
            &dir.join(name),
            &Options {
                output: modforge_parse::tex::convert::Output::Dir(dir.join("back")),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!written.is_empty(), "{name}");
    }
    assert!(dir.join("back/wall_dif.dds").exists());
    assert!(dir.join("back/floor_dif.dds").exists());
    let inputs = collect_import_inputs(&dir, false).unwrap();
    assert!(inputs.iter().any(|p| p.ends_with("wall_dif.tga")));
    assert!(inputs.iter().any(|p| p.ends_with("floor_dif.jpg")));
}
