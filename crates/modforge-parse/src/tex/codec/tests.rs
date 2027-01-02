//! Tests for `codec` (split out of `codec.rs` for readability).

use super::*;
use rusty_dds::DxgiFormat::*;

#[test]
fn srgb_patch_tags_colour_formats_only() {
    let px = [255u8; 4 * 4 * 4];
    for (target, want) in [
        (Target::Bc1, BC1_UNorm_sRGB),
        (Target::Bc3, BC3_UNorm_sRGB),
        (Target::Bc7, BC7_UNorm_sRGB),
        (Target::Rgba8, R8G8B8A8_UNorm_sRGB),
        (Target::Bc5, BC5_UNorm),
        (Target::Bc4, BC4_UNorm),
    ] {
        let bytes = encode_dds_srgb(&px, 4, 4, target, false).unwrap();
        let dds = Dds::read_limited(bytes.as_slice(), MAX_DDS_BYTES).unwrap();
        assert_eq!(dds.get_dxgi_format(), Some(want), "{target:?}");
    }
}

#[test]
fn bc6h_cubemap_decodes_via_f32_tonemap() {
    // Hand-built DX10 BC6H_UF16 cubemap header (env
    // probe shape): 4x4, 1 mip, 6 faces, one 16-byte
    // block per face. Zero blocks decode to black;
    // the point is no UnsupportedFormat refusal.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"DDS ");
    let mut header = [0u8; 124];
    header[0..4].copy_from_slice(&124u32.to_le_bytes());
    header[8..12].copy_from_slice(&4u32.to_le_bytes()); // height
    header[12..16].copy_from_slice(&4u32.to_le_bytes()); // width
    header[72..76].copy_from_slice(&32u32.to_le_bytes()); // pf size
    header[76..80].copy_from_slice(&0x4u32.to_le_bytes()); // DDPF_FOURCC
    header[80..84].copy_from_slice(b"DX10");
    bytes.extend_from_slice(&header);
    // dxgi BC6H_UF16=95, dimension TEXTURE2D=3,
    // misc TEXTURECUBE=4, array_size=6, alpha=0
    for v in [95u32, 3, 4, 6, 0] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes.extend_from_slice(&[0u8; 16 * 6]);
    let rgba = decode_dds(&bytes).unwrap();
    assert_eq!((rgba.width, rgba.height), (4, 4));
    assert_eq!(rgba.pixels.len(), 4 * 4 * 4);
    let dds = DdsView::parse(&bytes).unwrap();
    assert!(dds_info(&dds).contains("BC6H_UF16"), "{}", dds_info(&dds));
}

#[test]
fn tif_decodes_to_rgba() {
    let mut buf = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        2,
        2,
        image::Rgba([10, 20, 30, 255]),
    ))
    .write_to(&mut buf, image::ImageFormat::Tiff)
    .unwrap();
    let rgba = decode_raster(buf.get_ref()).unwrap();
    assert_eq!((rgba.width, rgba.height), (2, 2));
    assert_eq!(&rgba.pixels[..4], &[10, 20, 30, 255]);
}

#[test]
fn channel_view_isolates_channels() {
    let px = [10u8, 20, 30, 40, 50, 60, 70, 80];
    assert!(matches!(
        ChannelView::Rgba.apply(&px),
        std::borrow::Cow::Borrowed(_)
    ));
    assert_eq!(&*ChannelView::R.apply(&px), &[10, 0, 0, 255, 50, 0, 0, 255]);
    assert_eq!(&*ChannelView::G.apply(&px), &[0, 20, 0, 255, 0, 60, 0, 255]);
    assert_eq!(
        &*ChannelView::A.apply(&px),
        &[40, 40, 40, 255, 80, 80, 80, 255]
    );
}

#[test]
fn all_mips_decode_largest_first() {
    let px = vec![128u8; 64 * 64 * 4];
    let bytes = encode_dds(&px, 64, 64, Target::Bc3, true).unwrap();
    let dds = DdsView::parse(&bytes).unwrap();
    let mips = decode_dds_mips_obj(&dds).unwrap();
    assert_eq!(mips.len(), 7);
    assert_eq!((mips[0].width, mips[0].height), (64, 64));
    assert_eq!((mips[6].width, mips[6].height), (1, 1));
    assert_eq!(mips[3].pixels.len(), 8 * 8 * 4);
}

/// A small valid JPEG, encoded by the same `image` stack
/// the decoder uses.
fn sample_jpeg() -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        16,
        16,
        image::Rgb([200, 40, 90]),
    ))
    .write_to(&mut buf, image::ImageFormat::Jpeg)
    .unwrap();
    buf.into_inner()
}

/// Offset of the first DQT table header byte.
fn first_dqt_header(bytes: &[u8]) -> usize {
    let tables = jpeg_header_scan(bytes).expect("jpeg scan").tables;
    tables.first().expect("a DQT table").at
}

#[test]
fn bogus_dqt_jpeg_repairs_and_decodes() {
    let bytes = sample_jpeg();
    assert!(jpeg_dqt_problem(&bytes).is_none());
    let clean = decode_raster(&bytes).unwrap();
    // The shipped shape: precision nibble 1 + id 15 over
    // 64 values ("Bogus DQT index 15").
    let mut bogus = bytes.clone();
    let at = first_dqt_header(&bogus);
    bogus[at] = 0x1f;
    let problem = jpeg_dqt_problem(&bogus).expect("bogus DQT named");
    assert!(problem.contains("id 15"), "{problem}");
    // Strict decode refuses; tolerant path repairs the
    // header in memory and decodes the same image.
    image::load_from_memory(&bogus).unwrap_err();
    let repaired = decode_raster(&bogus).unwrap();
    assert_eq!((repaired.width, repaired.height), (16, 16));
    assert_eq!(repaired.pixels, clean.pixels);
    // Id-only bogus (8-bit precision, id 15) also repairs.
    let mut bogus = bytes;
    bogus[at] = 0x0f;
    assert!(jpeg_dqt_problem(&bogus).is_some());
    assert_eq!(decode_raster(&bogus).unwrap().pixels, clean.pixels);
}

#[test]
fn unrepairable_dqt_names_the_file_itself() {
    // DQT header bogus AND entropy data destroyed: repair
    // cannot prove a decode, so the error names the
    // invalid DQT in the file, not a generic failure.
    let mut bogus = sample_jpeg();
    let at = first_dqt_header(&bogus);
    bogus[at] = 0x1f;
    bogus.truncate(at + 70);
    let err = decode_raster(&bogus).unwrap_err().to_string();
    assert!(err.contains("invalid DQT"), "{err}");
    assert!(err.contains("hex/raw"), "{err}");
    // Non-JPEG garbage keeps the generic message.
    let err = decode_raster(b"not an image").unwrap_err().to_string();
    assert!(err.contains("cannot decode image"), "{err}");
    assert!(!err.contains("DQT"), "{err}");
    assert!(jpeg_dqt_problem(b"not an image").is_none());
}
