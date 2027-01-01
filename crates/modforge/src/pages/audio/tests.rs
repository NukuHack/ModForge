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
    assert_eq!(bucket_peaks(&[0.0, 0.0], 320), vec![0.0; 320]);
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
        held: None,
    };
    // No loose/pak source: compute_waveform must fail soft.
    assert!(super::compute_waveform(&entry).is_none());
}

#[test]
fn short_clip_waveform_fills_width() {
    // Regression: fixed 2048-frame chunks gave a short
    // sound ~12 bars (0.5 s at 48 kHz) and the 0.2 s
    // fixture a single bar. Adaptive chunking keeps one
    // chunk per frame at that length, so bucketing fills
    // the full bar count; even fewer chunks than bars
    // repeat stepwise to the full count.
    use super::{bucket_peaks, PeakChunks, MAX_PEAK_CHUNKS, WAVEFORM_BARS};
    let bytes = include_bytes!("../../../tests/fixtures/tone.ogg");
    let (peaks, _) = super::peaks_from(std::io::Cursor::new(bytes.to_vec())).expect("peaks decode");
    assert_eq!(peaks.len(), WAVEFORM_BARS);
    assert_eq!(bucket_peaks(&[0.5; 12], WAVEFORM_BARS).len(), WAVEFORM_BARS);
    let halves = bucket_peaks(&[1.0, 0.0], WAVEFORM_BARS);
    assert_eq!(halves[0], 1.0);
    assert_eq!(halves[WAVEFORM_BARS / 2 - 1], 1.0);
    assert_eq!(halves[WAVEFORM_BARS / 2], 0.0);
    // Long audio: merging bounds the chunk count and
    // preserves the loudest peak, bars unchanged.
    let mut long = PeakChunks::new();
    for frame in 0..1_000_000u64 {
        long.push_frame(if frame == 777_777 { 0.9 } else { 0.1 });
    }
    let chunks = long.finish();
    assert!(chunks.len() <= MAX_PEAK_CHUNKS, "{} chunks", chunks.len());
    let bars = bucket_peaks(&chunks, WAVEFORM_BARS);
    assert_eq!(bars.len(), WAVEFORM_BARS);
    assert_eq!(bars.iter().copied().fold(0.0f32, f32::max), 1.0);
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
    assert_eq!(modforge_core::audio::ogg_duration(bytes), Some(expected));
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
    assert!(modforge_core::audio::ogg_duration(b"not ogg").is_none());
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
    assert_eq!(
        modforge_core::audio::ogg_duration(bytes),
        Some(Duration::from_secs(20))
    );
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
    assert_eq!(format_time(Duration::ZERO), "0:00.00");
    assert_eq!(format_time(Duration::from_secs(65)), "1:05.00");
    assert_eq!(format_time(Duration::from_secs(3661)), "1:01:01.00");
    // Hundredths, rounded to nearest with carry: a
    // sub-second sound no longer reads 0:00 / 0:00.
    assert_eq!(format_time(Duration::from_millis(250)), "0:00.25");
    assert_eq!(format_time(Duration::from_millis(454)), "0:00.45");
    assert_eq!(format_time(Duration::from_millis(456)), "0:00.46");
    assert_eq!(format_time(Duration::from_millis(59_999)), "1:00.00");
    let total = Duration::from_secs(100);
    assert_eq!(seek_target(total, 0.5), Duration::from_secs(50));
    assert_eq!(seek_target(total, -1.0), Duration::ZERO);
    assert_eq!(seek_target(total, 2.0), total);
}

#[test]
fn length_ui_maps_zero_to_open_bounds() {
    use std::time::Duration;
    let ui = crate::pages::AudioLengthUi::default();
    assert!(ui.include_unknown, "unknown shown by default");
    assert!(!ui.filter().is_active());
    let ui = crate::pages::AudioLengthUi {
        min_secs: 2.5,
        max_secs: 0.0,
        include_unknown: false,
    };
    let filter = ui.filter();
    assert_eq!(filter.min, Some(Duration::from_secs_f32(2.5)));
    assert_eq!(filter.max, None);
    assert!(!filter.include_unknown);
    assert_eq!(super::trim_secs(2.0), "2");
    assert_eq!(super::trim_secs(2.5), "2.5");
    assert_eq!(super::trim_secs(0.25), "0.25");
}
