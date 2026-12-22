//! Tests for `image` (split out of `image.rs` for readability).

use super::*;

#[test]
fn profiles() {
    assert_eq!(
        FormatProfile::detect("rock_dif.dds"),
        FormatProfile::Diffuse
    );
    assert_eq!(FormatProfile::detect("rock_NRM.png"), FormatProfile::Normal);
    assert_eq!(FormatProfile::detect("thing_id.png"), FormatProfile::Id);
    assert_eq!(
        FormatProfile::detect("whatever.png"),
        FormatProfile::Unknown
    );
    assert_eq!(FormatProfile::detect("x.png"), FormatProfile::Unknown);
}

#[test]
fn import_png_and_garbage() {
    let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]));
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let result = import_texture("rock_dif.png", &png, None);
    assert!(
        matches!(result.outcome, TextureImportOutcome::Converted { .. }),
        "{}",
        result.summary()
    );
    assert!(result.converted_dds().unwrap().starts_with(b"DDS "));
    assert!(matches!(
        result.outcome,
        TextureImportOutcome::Converted {
            output_format: "BC7",
            ..
        }
    ));
    // diffuse imports are sRGB-tagged like the game's own textures
    let dds = rusty_dds::Dds::read_limited(
        result.converted_dds().unwrap(),
        crate::tex::codec::MAX_DDS_BYTES,
    )
    .unwrap();
    assert_eq!(
        dds.get_dxgi_format(),
        Some(rusty_dds::DxgiFormat::BC7_UNorm_sRGB)
    );
    assert_eq!(
        FormatProfile::detect("rock_ddna.png"),
        FormatProfile::Normal
    );
    // Undetected is not "manual"; a tiny texture's
    // RGBA8 fallback is named as written.
    let plain = import_texture("whatever.png", &png, None);
    assert!(
        plain.summary().contains("[auto, undetected]"),
        "{}",
        plain.summary()
    );
    let tiny_img = image::RgbaImage::from_pixel(2, 8, image::Rgba([0, 255, 0, 255]));
    let mut tiny_png = Vec::new();
    tiny_img
        .write_to(
            &mut std::io::Cursor::new(&mut tiny_png),
            image::ImageFormat::Png,
        )
        .unwrap();
    let tiny = import_texture("rock_dif.png", &tiny_png, None);
    assert!(
        tiny.summary().contains("Output: RGBA8"),
        "{}",
        tiny.summary()
    );
    let bad = import_texture("rock_dif.png", b"garbage", None);
    assert!(matches!(bad.outcome, TextureImportOutcome::Failed { .. }));
}

#[test]
fn kcd_prefs_round_trip() {
    let dir = std::env::temp_dir().join(format!("modforge-kcdprefs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("kcd-converter.properties");
    let prefs = KcdPrefs {
        input: "/in".into(),
        output: "/out".into(),
        save_raw: true,
        remember_paths: false,
        ..Default::default()
    };
    prefs.save(&path).unwrap();
    let back = KcdPrefs::load(&path);
    assert_eq!(back.input, ""); // rememberPaths=false drops paths
    assert!(back.save_raw);
    assert!(!back.remember_paths);
    let _ = std::fs::remove_dir_all(&dir);
}
