//! Tests for `crch` (split out of `crch.rs`).

use super::*;

/// Synthetic CrCh file: header + table at 0x10 + payloads
/// in table order. Entries are (type, version, id, payload).
fn synthetic(entries: &[(i16, i16, i32, &[u8])]) -> Vec<u8> {
    let mut offset = CRCH_HEADER_BYTES + entries.len() * CRCH_ENTRY_BYTES;
    let mut out = Vec::new();
    out.extend_from_slice(CRCH_MAGIC);
    out.extend_from_slice(&CRCH_VERSION.to_le_bytes());
    out.extend_from_slice(&i32::try_from(entries.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&16i32.to_le_bytes());
    for (ty, ver, id, payload) in entries {
        out.extend_from_slice(&ty.to_le_bytes());
        out.extend_from_slice(&ver.to_le_bytes());
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&i32::try_from(payload.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&i32::try_from(offset).unwrap().to_le_bytes());
        offset += payload.len();
    }
    for (_, _, _, payload) in entries {
        out.extend_from_slice(payload);
    }
    out
}

fn sample() -> Vec<u8> {
    synthetic(&[
        (0x1000, 0x800, 1, b"mesh-bytes-here"),
        (0x1012, 0x800, 2, b"Objects/test.mtl\0"),
        (0x1016, 0x800, 3, &[7u8; 24]),
    ])
}

#[test]
fn header_shape_is_crch_f_then_version_7() {
    // The observed family header: "CrCh" + 46 07 00 00
    // ('F', 7) + count + table offset 0x10.
    let bytes = sample();
    assert_eq!(&bytes[..8], b"CrChF\x07\0\0");
    assert_eq!(i32le(&bytes, 8), Some(3));
    assert_eq!(i32le(&bytes, 12), Some(0x10));
}

#[test]
fn strict_table_parses_and_payloads_slice() {
    let bytes = sample();
    let table = parse_crch_table(&bytes).expect("strict parse");
    assert_eq!(table.version, CRCH_VERSION);
    assert_eq!(table.table_offset, 0x10);
    assert_eq!(table.chunks.len(), 3);
    assert_eq!(table.chunks[0].type_name(), Some("mesh"));
    assert_eq!(table.chunks[1].type_name(), Some("material name"));
    assert_eq!(
        table.chunks[0].payload(&bytes),
        Some(&b"mesh-bytes-here"[..])
    );
    // Unknown types stay unnamed hex.
    let odd = synthetic(&[(0x7777, 1, 9, b"x")]);
    assert_eq!(parse_crch_table(&odd).unwrap().chunks[0].type_name(), None);
}

#[test]
fn metadata_clean_file_has_lines_and_no_problems() {
    for name in [
        "Objects/a.cgf",
        "a.skin",
        "a.caf",
        "a.dba",
        "a.cga",
        "a.chr",
        "a.cgfm",
        "a.CGF",
        "a.skinm",
        "a.anm",
        "Animations/DirectionalBlends.img",
    ] {
        assert!(is_crch_file(name), "{name}");
        let bytes = sample();
        let meta = crch_metadata(name, &bytes, bytes.len() as u64).unwrap();
        assert!(meta.problems.is_empty(), "{name}: {:?}", meta.problems);
        assert_eq!(meta.chunks.len(), 3);
        assert!(meta.lines[0].contains("0x746 (known)"), "{}", meta.lines[0]);
    }
    // .cax is a CAXCACHE geometry cache, not CrCh
    // (real GeomCaches.pak sample, 2027-01-02).
    assert!(!is_crch_file("Objects/flag.cax"));
    assert!(crch_metadata("Objects/flag.cax", b"CAXCACHE....", 12).is_none());
    let note = geom_cache_note("Objects/flag.cax", b"CAXCACHE\x01\x00").unwrap();
    assert!(note.contains("CAXCACHE"), "{note}");
    assert!(geom_cache_note("a.cgf", b"CrCh").is_none());
    assert!(!is_crch_file("a.xml"));
    assert!(!is_crch_file("a.cgf.bak"));
    assert!(crch_metadata("a.xml", &sample(), 10).is_none());
}

#[test]
fn metadata_names_corrupt_shapes() {
    let check = |bytes: &[u8], total: u64, needle: &str| {
        let meta = crch_metadata("a.cgf", bytes, total).unwrap();
        assert!(
            meta.problems.iter().any(|p| p.contains(needle)),
            "{needle:?} in {:?}",
            meta.problems
        );
    };
    check(b"CrCh", 4, "truncated header");
    check(&[0u8; 64], 64, "not CrCh magic");
    // Absurd count: the table it claims runs past EOF
    // (no count cap — 295556 chunks is a real .img).
    // Negative count is its own problem.
    let mut bytes = sample();
    bytes[8..12].copy_from_slice(&i32::MAX.to_le_bytes());
    check(&bytes, bytes.len() as u64, "runs past");
    bytes[8..12].copy_from_slice(&(-1i32).to_le_bytes());
    check(&bytes, bytes.len() as u64, "chunk count -1 is negative");
    // Empty table.
    bytes[8..12].copy_from_slice(&0i32.to_le_bytes());
    check(&bytes, bytes.len() as u64, "empty");
    // Table offset into the header / past EOF / negative.
    let mut bytes = sample();
    bytes[12..16].copy_from_slice(&4i32.to_le_bytes());
    check(&bytes, bytes.len() as u64, "overlaps the 16-byte header");
    bytes[12..16].copy_from_slice(&10_000i32.to_le_bytes());
    check(&bytes, bytes.len() as u64, "runs past");
    bytes[12..16].copy_from_slice(&(-16i32).to_le_bytes());
    check(&bytes, bytes.len() as u64, "negative");
    // Table itself truncated by EOF (count lies).
    let mut bytes = sample();
    bytes[8..12].copy_from_slice(&50i32.to_le_bytes());
    check(&bytes, bytes.len() as u64, "runs past");
    // Payload past EOF, negative size, duplicate id,
    // payload overlapping the table, overlapping payloads.
    let mut bytes = sample();
    bytes[16 + 8..16 + 12].copy_from_slice(&i32::MAX.to_le_bytes());
    check(&bytes, bytes.len() as u64, "runs past");
    let mut bytes = sample();
    bytes[16 + 8..16 + 12].copy_from_slice(&(-5i32).to_le_bytes());
    check(&bytes, bytes.len() as u64, "negative size/offset");
    let mut bytes = sample();
    bytes[32 + 4..32 + 8].copy_from_slice(&1i32.to_le_bytes());
    check(&bytes, bytes.len() as u64, "duplicate chunk id 1");
    let mut bytes = sample();
    bytes[16 + 12..16 + 16].copy_from_slice(&16i32.to_le_bytes());
    check(
        &bytes,
        bytes.len() as u64,
        "overlaps the header/chunk table",
    );
    let mut bytes = sample();
    // Second payload onto the first payload's range.
    let first_offset = i32le(&bytes, 16 + 12).unwrap();
    bytes[32 + 12..32 + 16].copy_from_slice(&first_offset.to_le_bytes());
    check(&bytes, bytes.len() as u64, "overlaps chunk id 1");
}

#[test]
fn metadata_prefix_read_is_not_a_problem() {
    // Table bounds consistent with the real file but past
    // the prefix read: noted, not flagged.
    let bytes = sample();
    let meta = crch_metadata("a.cgf", &bytes[..16], bytes.len() as u64).unwrap();
    assert!(meta.problems.is_empty(), "{:?}", meta.problems);
    assert!(meta.chunks.is_empty());
    assert!(
        meta.lines
            .iter()
            .any(|l| l.contains("first 0 of 3 chunk row(s) read")),
        "{:?}",
        meta.lines
    );
    // Unknown version: reported, not a problem.
    let mut bytes = sample();
    bytes[4..8].copy_from_slice(&0x999i32.to_le_bytes());
    let meta = crch_metadata("a.dba", &bytes, bytes.len() as u64).unwrap();
    assert!(meta.problems.is_empty(), "{:?}", meta.problems);
    assert!(meta.lines[0].contains("not the known 0x746"));
    // Strict parse does not gate version either.
    assert!(parse_crch_table(&bytes).is_some());
}

#[test]
fn strict_table_rejects_corrupt_shapes() {
    assert!(parse_crch_table(b"").is_none());
    assert!(parse_crch_table(b"CrCh").is_none());
    assert!(parse_crch_table(&[0u8; 64]).is_none());
    let mut bytes = sample();
    bytes.truncate(bytes.len() - 1); // last payload short
    assert!(parse_crch_table(&bytes).is_none());
    let mut bytes = sample();
    bytes[8..12].copy_from_slice(&i32::MAX.to_le_bytes());
    assert!(parse_crch_table(&bytes).is_none());
    let mut bytes = sample();
    bytes[16 + 12..16 + 16].copy_from_slice(&(-1i32).to_le_bytes());
    assert!(parse_crch_table(&bytes).is_none());
}

#[test]
fn truncated_and_mutated_headers_never_panic() {
    // Fuzz-shaped: every prefix and single-byte mutations
    // of the header/table region parse or refuse cleanly.
    let bytes = sample();
    for len in 0..=bytes.len() {
        let _ = parse_crch_table(&bytes[..len]);
        let _ = crch_metadata("a.skin", &bytes[..len], bytes.len() as u64);
        let _ = crch_metadata("a.skin", &bytes[..len], len as u64);
    }
    for at in 0..64.min(bytes.len()) {
        for value in [0u8, 0x7f, 0xff] {
            let mut mutated = bytes.clone();
            mutated[at] = value;
            let _ = parse_crch_table(&mutated);
            let meta = crch_metadata("a.caf", &mutated, mutated.len() as u64).unwrap();
            assert!(meta.problems.len() <= 21, "{:?}", meta.problems);
        }
    }
}

#[test]
fn crytek_variant_recognized_by_magic_not_extension() {
    // Real shape (chest-a_open.anm, 2027-01-02): CryTek
    // magic, binary header, NUL-terminated source path /
    // export date / author strings.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"CryTek\0\0\0\0\xff\xffE\x07\0\0\xe8\x02\0\0");
    bytes.extend_from_slice(b"W:\\WH\\Data\\Objects\\props\\chest_01\\chest_01.max\0");
    bytes.extend_from_slice(b"Tue Mar 17 11:24:17 2015\n\0");
    bytes.extend_from_slice(b"pavla.ferstova@EXAMPLE-DT\0");
    bytes.extend_from_slice(&[0xcc; 32]);
    for name in ["chest-a_open.anm", "a.cgf", "a.img", "a.dba"] {
        let meta = crch_metadata(name, &bytes, bytes.len() as u64).unwrap();
        assert_eq!(meta.variant, CrchVariant::CryTek, "{name}");
        assert!(meta.problems.is_empty(), "{name}: {:?}", meta.problems);
        assert!(meta.chunks.is_empty());
        let lines = meta.lines.join("\n");
        assert!(lines.contains("source: W:"), "{name}: {lines}");
        assert!(lines.contains("chest_01.max"), "{name}: {lines}");
        assert!(lines.contains("exported: Tue Mar 17"), "{name}: {lines}");
        assert!(
            lines.contains("author: pavla.ferstova@EXAMPLE-DT"),
            "{name}: {lines}"
        );
    }
    // CrCh .anm sibling still gets the chunk table.
    let bytes = sample();
    let meta = crch_metadata("chest-fancy-b_close.anm", &bytes, bytes.len() as u64).unwrap();
    assert_eq!(meta.variant, CrchVariant::ChunkTable);
    assert_eq!(meta.chunks.len(), 3);
    // Control bytes in stamped strings never reach lines.
    let mut dirty = b"CryTek\0\0".to_vec();
    dirty.extend_from_slice(b"ab\x01cd\x07efgh\0");
    let meta = crch_metadata("a.anm", &dirty, dirty.len() as u64).unwrap();
    assert!(
        meta.lines.iter().all(|l| !l.chars().any(char::is_control)),
        "{:?}",
        meta.lines
    );
}

#[test]
fn huge_chunk_count_is_legitimate_when_table_fits() {
    // FacialAnimations.img shape: 295556 chunks. Build the
    // header + table only (payloads zero-size at table
    // end) — bounds are judged against total_size.
    let count = 295_556i32;
    let table_end = CRCH_HEADER_BYTES as u64 + count as u64 * CRCH_ENTRY_BYTES as u64;
    let mut bytes = Vec::with_capacity(table_end as usize);
    bytes.extend_from_slice(CRCH_MAGIC);
    bytes.extend_from_slice(&CRCH_VERSION.to_le_bytes());
    bytes.extend_from_slice(&count.to_le_bytes());
    bytes.extend_from_slice(&16i32.to_le_bytes());
    for id in 1..=count {
        bytes.extend_from_slice(&0x3008i16.to_le_bytes());
        bytes.extend_from_slice(&0x970i16.to_le_bytes());
        bytes.extend_from_slice(&id.to_le_bytes());
        bytes.extend_from_slice(&0i32.to_le_bytes()); // size
        bytes.extend_from_slice(&(table_end as i32).to_le_bytes());
    }
    let meta = crch_metadata("Animations/FacialAnimations.img", &bytes, table_end).unwrap();
    assert!(meta.problems.is_empty(), "{:?}", meta.problems);
    assert_eq!(meta.chunk_count, Some(count));
    // Stored rows are capped for preview; count is exact.
    assert_eq!(meta.chunks.len(), CRCH_STORED_ROWS);
    assert!(
        meta.lines[0].contains("295556 chunk(s)"),
        "{}",
        meta.lines[0]
    );
    // Prefix read of the same file: first rows previewed,
    // unread tail noted, still no problem.
    let prefix = &bytes[..CRCH_HEADER_BYTES + 100 * CRCH_ENTRY_BYTES];
    let meta = crch_metadata("Animations/FacialAnimations.img", prefix, table_end).unwrap();
    assert!(meta.problems.is_empty(), "{:?}", meta.problems);
    assert_eq!(meta.chunks.len(), 100);
    assert!(
        meta.lines.iter().any(|l| l.contains("first 100 of 295556")),
        "{:?}",
        meta.lines
    );
    // Same count, file too small for the table: flagged.
    let meta = crch_metadata("a.img", prefix, 1024).unwrap();
    assert!(
        meta.problems.iter().any(|p| p.contains("runs past")),
        "{:?}",
        meta.problems
    );
}
