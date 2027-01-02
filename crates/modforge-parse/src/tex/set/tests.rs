//! Tests for `set` (split out of `set.rs` for readability).

use super::*;
use crate::tex::codec::{encode_dds, encode_dds_srgb, Target};

fn encoded(w: u32, h: u32, target: Target) -> Vec<u8> {
    let px = vec![200u8; (w * h * 4) as usize];
    encode_dds(&px, w, h, target, true).expect("encode")
}

#[test]
fn part_kind_classifies_every_member() {
    assert_eq!(part_kind("a/x.dds"), Some(("a/x.dds", PartKind::Main)));
    assert_eq!(
        part_kind("a/x.DDS.A"),
        Some(("a/x.DDS", PartKind::AlphaMain))
    );
    assert_eq!(part_kind("x.dds.12"), Some(("x.dds", PartKind::Colour(12))));
    assert_eq!(part_kind("x.dds.3a"), Some(("x.dds", PartKind::Alpha(3))));
    assert_eq!(
        part_kind("x.dds.0"),
        Some(("x.dds", PartKind::Inert { alpha: false }))
    );
    assert_eq!(
        part_kind("x.dds.01a"),
        Some(("x.dds", PartKind::Inert { alpha: true }))
    );
    assert_eq!(
        part_kind("x.dds.64"),
        Some(("x.dds", PartKind::Inert { alpha: false }))
    );
    assert_eq!(part_kind("x.dds.bak"), None);
    assert_eq!(part_kind("x.png"), None);
}

#[test]
fn format_detection_from_header_not_name() {
    let px = vec![255u8; 64 * 64 * 4];
    let srgb = encode_dds_srgb(&px, 64, 64, Target::Bc7, true).expect("encode");
    let info = parse_header(&srgb[..148], srgb.len() as u64, false).expect("header");
    let format = info.format.expect("format");
    assert_eq!(format.label, "BC7 sRGB");
    assert_eq!(format.bc, Some(7));
    assert!(format.srgb && format.has_alpha);
    assert_eq!((info.width, info.height, info.mips), (64, 64, Some(7)));
    assert!(info.plain_chain);

    let normal = encoded(64, 64, Target::Bc5);
    let info = parse_header(&normal[..148], normal.len() as u64, false).expect("header");
    let format = info.format.expect("format");
    assert_eq!(format.label, "BC5 UNORM");
    assert!(!format.srgb && !format.has_alpha);

    // Alpha companion: same header, magic trimmed.
    let alpha = encoded(64, 64, Target::Bc4);
    let info = parse_header(&alpha[4..148], (alpha.len() - 4) as u64, true).expect("header");
    assert_eq!(info.format.expect("format").label, "BC4 UNORM");
    assert_eq!(info.header_len, 144);
}

#[test]
fn header_notes_name_odd_but_legal_shapes() {
    let npot = encoded(100, 50, Target::Bc3);
    let info = parse_header(&npot[..148], npot.len() as u64, false).expect("header");
    assert!(
        info.notes.iter().any(|n| n.contains("non-power-of-two")),
        "{:?}",
        info.notes
    );
    // A healthy full chain has nothing odd to report.
    let pot = encoded(64, 64, Target::Bc3);
    let info = parse_header(&pot[..148], pot.len() as u64, false).expect("header");
    assert!(info.notes.is_empty(), "{:?}", info.notes);
}

#[test]
fn split_then_diagnose_round_trip_is_clean() {
    // 256x256 BC7: mips 256..1, main holds <=64, parts .1/.2.
    let bytes = encoded(256, 256, Target::Bc7);
    let parts = split_parts(&bytes, false).expect("split");
    assert_eq!(
        parts.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>(),
        ["", ".1", ".2"]
    );
    // Reassembly order (.2, .1, main tail) is the payload.
    let payload: Vec<u8> = parts[2]
        .1
        .iter()
        .chain(&parts[1].1)
        .chain(&parts[0].1[148..])
        .copied()
        .collect();
    assert_eq!(payload, bytes[148..]);

    let members: Vec<(String, u64)> = parts
        .iter()
        .map(|(suffix, data)| (format!("tex/x_dif.dds{suffix}"), data.len() as u64))
        .collect();
    let (colour, alpha) = chains_from_members(
        members.iter().map(|(n, s)| (n.as_str(), *s)),
        Some((&parts[0].1[..148], parts[0].1.len() as u64)),
        None,
    );
    let header = colour.header.as_ref().expect("header");
    assert_eq!(header.expected_parts(parts[0].1.len() as u64), Some(2));
    assert_eq!(
        diagnose_set(&colour, &alpha, OrphanPolicy::Report, &|_, _| false),
        Vec::new()
    );

    // Alpha split: magic trimmed, a-suffixed parts.
    let alpha_parts = split_parts(&bytes, true).expect("split alpha");
    assert_eq!(alpha_parts[0].0, ".a");
    assert_eq!(alpha_parts[0].1.len(), parts[0].1.len() - 4);
    assert_eq!(alpha_parts[1].0, ".1a");
}

#[test]
fn diagnosis_names_missing_extra_inert_and_orphan() {
    let bytes = encoded(256, 256, Target::Bc7);
    let parts = split_parts(&bytes, false).expect("split");
    let main = &parts[0].1;
    // Ship main + .2 only, plus an inert .0: .1 is missing,
    // .0 never loads.
    let members = [
        ("x.dds", main.len() as u64),
        ("x.dds.2", parts[2].1.len() as u64),
        ("x.dds.0", 16),
    ];
    let (colour, alpha) =
        chains_from_members(members, Some((&main[..148], main.len() as u64)), None);
    let problems = diagnose_set(&colour, &alpha, OrphanPolicy::Report, &|_, _| false);
    let text: Vec<String> = problems.iter().map(ToString::to_string).collect();
    assert!(
        text.iter().any(|t| t.contains(".0 is never loaded")),
        "{text:?}"
    );
    assert!(
        text.iter().any(|t| t.contains("missing part(s) .1")),
        "{text:?}"
    );
    // Supplied by another origin: no missing warning.
    let problems = diagnose_set(&colour, &alpha, OrphanPolicy::Report, &|_, n| n == 1);
    assert!(
        !problems
            .iter()
            .any(|p| matches!(p, SetProblem::MissingParts { .. })),
        "{problems:?}"
    );

    // Wrong-sized and extra parts.
    let members = [
        ("x.dds", main.len() as u64),
        ("x.dds.1", 8),
        ("x.dds.2", parts[2].1.len() as u64),
        ("x.dds.3", 8),
    ];
    let (colour, alpha) =
        chains_from_members(members, Some((&main[..148], main.len() as u64)), None);
    let problems = diagnose_set(&colour, &alpha, OrphanPolicy::Report, &|_, _| false);
    assert!(
        problems
            .iter()
            .any(|p| matches!(p, SetProblem::WrongPartSize { n: 1, .. })),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| matches!(p, SetProblem::ExtraPart { n: 3, .. })),
        "{problems:?}"
    );

    // Orphans: reported for a chosen set, silent for the
    // validator's partial-override policy.
    let (colour, alpha) = chains_from_members([("x.dds.1", 8), ("x.dds.a", 200)], None, None);
    let reported = diagnose_set(&colour, &alpha, OrphanPolicy::Report, &|_, _| false);
    assert!(
        reported
            .iter()
            .any(|p| matches!(p, SetProblem::OrphanParts { alpha: false, .. })),
        "{reported:?}"
    );
    assert_eq!(
        diagnose_set(&colour, &alpha, OrphanPolicy::PartialOverrideOk, &|_, _| {
            false
        }),
        Vec::new()
    );
}

#[test]
fn alpha_dimension_mismatch_and_short_alpha() {
    let colour_bytes = encoded(64, 64, Target::Bc7);
    let alpha_bytes = encoded(32, 32, Target::Bc4);
    let (colour, alpha) = chains_from_members(
        [
            ("x.dds", colour_bytes.len() as u64),
            ("x.dds.a", (alpha_bytes.len() - 4) as u64),
        ],
        Some((&colour_bytes[..148], colour_bytes.len() as u64)),
        Some((&alpha_bytes[4..148], (alpha_bytes.len() - 4) as u64)),
    );
    let problems = diagnose_set(&colour, &alpha, OrphanPolicy::Report, &|_, _| false);
    assert!(
        problems
            .iter()
            .any(|p| matches!(p, SetProblem::AlphaDimensionMismatch { .. })),
        "{problems:?}"
    );
    let (colour, alpha) = chains_from_members([("x.dds", 200), ("x.dds.a", 40)], None, None);
    let problems = diagnose_set(&colour, &alpha, OrphanPolicy::Report, &|_, _| false);
    assert_eq!(problems, vec![SetProblem::AlphaTooShort { size: 40 }]);
}
