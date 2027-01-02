//! Tests for `tex::convert` pixel conversion (the byte
//! contract the importer encodes from).

use super::*;

#[test]
fn pixels_into_rgba8_per_variant() {
    // Already RGBA8: bytes pass through untouched.
    let rgba = image::DynamicImage::ImageRgba8(
        image::RgbaImage::from_raw(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap(),
    );
    assert_eq!(Pixels::Dynamic(rgba).into_rgba8(), [1, 2, 3, 4, 5, 6, 7, 8]);
    // RGB8 gains opaque alpha.
    let rgb =
        image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(1, 1, vec![9, 8, 7]).unwrap());
    assert_eq!(Pixels::Dynamic(rgb).into_rgba8(), [9, 8, 7, 255]);
    // Float: clamp + round, NaN maps to 255 (image crate rule).
    assert_eq!(
        Pixels::FloatRgba(vec![0.0, 0.5, 1.0, f32::NAN, -1.0, 2.0, 0.25, 1.0]).into_rgba8(),
        [0, 128, 255, 255, 0, 255, 64, 255]
    );
}
