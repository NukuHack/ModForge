//! Tests for `audio` (split out of `audio.rs` for readability).

#[test]
fn vorbis_ogg_decodes() {
    // Regression: rodio's feature is `vorbis` (enabling the
    // lewton dependency alone compiles no decoder, so every
    // .ogg failed with "Unrecognized format").
    use rodio::Source as _;
    let bytes = include_bytes!("../../../tests/fixtures/tone.ogg");
    let decoder = rodio::Decoder::new(std::io::Cursor::new(bytes.to_vec()))
        .expect("ogg vorbis fixture decodes");
    assert_eq!(decoder.channels(), 1);
    assert!(decoder.count() > 0, "fixture yields samples");
}

#[test]
fn waveform_peaks_bucket_and_normalize() {
    use super::bucket_peaks;
    assert!(bucket_peaks(&[], 320).is_empty());
    assert_eq!(bucket_peaks(&[0.0, 0.0], 320), [0.0, 0.0]);
    let peaks = bucket_peaks(&[0.25, 0.5, 1.0, 0.125], 2);
    assert_eq!(peaks, [0.5, 1.0]);
    // Fixture decodes to non-silent normalized bars.
    let bytes = include_bytes!("../../../tests/fixtures/tone.ogg");
    let entry = modforge_core::audio::CollectedAudio {
        inner: "tone.ogg".to_owned(),
        source: String::new(),
        pak: None,
        loose: None,
        size: bytes.len() as u64,
        localization: false,
    };
    // No loose/pak source: compute_waveform must fail soft.
    assert!(super::compute_waveform(&entry).is_none());
}

#[test]
fn ogg_duration_from_granule_and_waveform() {
    // Regression: rodio's Vorbis decoder reports no
    // total_duration and cannot seek, so length comes
    // from the Ogg container / decoded frames. Fixture:
    // 1600 frames at 8 kHz = 0.2 s.
    use rodio::Source as _;
    use std::time::Duration;
    let bytes = include_bytes!("../../../tests/fixtures/tone.ogg");
    let decoder = rodio::Decoder::new(std::io::Cursor::new(bytes.to_vec()))
        .expect("ogg vorbis fixture decodes");
    assert_eq!(decoder.total_duration(), None);
    let expected = Duration::from_millis(200);
    assert_eq!(super::ogg_duration(bytes), Some(expected));
    let (peaks, duration) =
        super::peaks_from(std::io::Cursor::new(bytes.to_vec())).expect("peaks decode");
    assert!(!peaks.is_empty());
    // Decoded frames include encoder padding, so this is
    // approximate; the granule length above is exact and
    // takes precedence wherever both are known.
    assert!(duration.is_some_and(|d| d >= expected && d < Duration::from_millis(300)));
    // Seek slice: single audio page, so no slicing; the
    // caller decode-and-skips instead. Garbage is None.
    assert!(super::ogg_seek_slice(bytes, Duration::from_millis(100)).is_none());
    assert!(super::ogg_duration(b"not ogg").is_none());
}

#[test]
fn ogg_seek_slice_decodes_from_mid_stream() {
    // 20 s multi-page fixture: slicing at 10 s must give
    // a stream lewton accepts (headers + mid pages), with
    // only a sub-page remainder left to skip and about
    // 10 s of samples after it.
    use rodio::Source as _;
    use std::time::Duration;
    let bytes = include_bytes!("../../../tests/fixtures/tone-long.ogg");
    assert_eq!(super::ogg_duration(bytes), Some(Duration::from_secs(20)));
    let (sliced, remainder) =
        super::ogg_seek_slice(bytes, Duration::from_secs(10)).expect("slice at 10s");
    assert!(remainder < Duration::from_millis(1100), "{remainder:?}");
    assert!(sliced.len() < bytes.len());
    let decoder = rodio::Decoder::new(std::io::Cursor::new(sliced)).expect("sliced ogg decodes");
    let rate = u64::from(decoder.sample_rate());
    let channels = u64::from(decoder.channels());
    let frames = decoder.skip_duration(remainder).count() as u64 / channels;
    let secs = frames as f64 / rate as f64;
    assert!((9.5..10.5).contains(&secs), "remaining {secs}s");
}

#[test]
fn time_format_and_seek_clamp() {
    use super::{format_time, seek_target};
    use std::time::Duration;
    assert_eq!(format_time(Duration::ZERO), "0:00");
    assert_eq!(format_time(Duration::from_secs(65)), "1:05");
    assert_eq!(format_time(Duration::from_secs(3661)), "1:01:01");
    let total = Duration::from_secs(100);
    assert_eq!(seek_target(total, 0.5), Duration::from_secs(50));
    assert_eq!(seek_target(total, -1.0), Duration::ZERO);
    assert_eq!(seek_target(total, 2.0), total);
}
