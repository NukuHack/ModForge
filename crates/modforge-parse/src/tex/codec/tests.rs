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
