use super::*;

/// Synthetic version-3 table in the vanilla shape:
/// 2 rows × 16 bytes (i32 + pad + u64 string offset),
/// deduplicated string blob.
fn synthetic() -> Vec<u8> {
    let blob = b"alpha\0beta\0";
    let mut data = Vec::new();
    data.extend_from_slice(&3u32.to_le_bytes());
    data.extend_from_slice(&0x0123_4567_89ab_cdefu64.to_le_bytes());
    data.extend_from_slice(&2u32.to_le_bytes()); // table version
    data.extend_from_slice(&2u32.to_le_bytes()); // rows
    data.extend_from_slice(&(blob.len() as u32).to_le_bytes());
    data.extend_from_slice(&2u32.to_le_bytes()); // strings
    for (id, offset) in [(1i32, 0u64), (2, 6)] {
        data.extend_from_slice(&id.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&offset.to_le_bytes());
    }
    data.extend_from_slice(blob);
    data
}

#[test]
fn inspects_vanilla_shaped_table() {
    let data = synthetic();
    let info = inspect_tbl(&data).unwrap();
    assert_eq!(info.version, 3);
    assert_eq!(info.schema_hash, 0x0123_4567_89ab_cdef);
    assert_eq!(info.table_version, 2);
    assert_eq!(info.row_count, 2);
    assert_eq!(info.row_size, Some(16));
    assert_eq!(info.strings, ["alpha", "beta"]);
    assert_eq!(info.duplicate_strings, 0);
    assert_eq!(tbl_row_region(&data, &info).len(), 32);
}

#[test]
fn empty_table_is_header_only() {
    // The two 0-row vanilla tables are exactly this.
    let mut data = Vec::new();
    data.extend_from_slice(&3u32.to_le_bytes());
    data.extend_from_slice(&7u64.to_le_bytes());
    data.extend_from_slice(&1u32.to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes());
    let info = inspect_tbl(&data).unwrap();
    assert_eq!(info.row_count, 0);
    assert_eq!(info.row_size, None);
    assert!(info.strings.is_empty());
}

#[test]
fn rejects_broken_shapes_by_name() {
    assert_eq!(inspect_tbl(&[]), Err(TblError::Empty));
    assert_eq!(inspect_tbl(&[3, 0, 0]), Err(TblError::TooShort { len: 3 }));

    let mut data = synthetic();
    data[0] = 4;
    assert_eq!(inspect_tbl(&data), Err(TblError::UnsupportedVersion(4)));

    // Truncated blob: claimed bytes no longer fit.
    let mut data = synthetic();
    data.truncate(data.len() - 3);
    assert!(matches!(
        inspect_tbl(&data),
        Err(TblError::StringBlobOverruns { .. } | TblError::RowRegionMismatch { .. })
    ));

    // Row region not divisible by the row count.
    let mut data = synthetic();
    data[16] = 3; // claim 3 rows over 32 row bytes
    assert_eq!(
        inspect_tbl(&data),
        Err(TblError::RowRegionMismatch {
            row_bytes: 32,
            row_count: 3
        })
    );

    // String count lies.
    let mut data = synthetic();
    data[24] = 5;
    assert_eq!(
        inspect_tbl(&data),
        Err(TblError::StringCountMismatch {
            claimed: 5,
            found: 2
        })
    );

    // Unterminated blob (same length, last NUL replaced).
    let mut data = synthetic();
    let last = data.len() - 1;
    data[last] = b'x';
    assert_eq!(inspect_tbl(&data), Err(TblError::StringBlobUnterminated));

    // Non-UTF-8 string bytes.
    let mut data = synthetic();
    let pos = data.len() - 3;
    data[pos] = 0xff;
    assert!(matches!(
        inspect_tbl(&data),
        Err(TblError::StringNotUtf8 { .. })
    ));
}

#[test]
fn duplicate_strings_are_counted_not_rejected() {
    let blob = b"same\0same\0";
    let mut data = Vec::new();
    data.extend_from_slice(&3u32.to_le_bytes());
    data.extend_from_slice(&0u64.to_le_bytes());
    data.extend_from_slice(&1u32.to_le_bytes());
    data.extend_from_slice(&1u32.to_le_bytes());
    data.extend_from_slice(&(blob.len() as u32).to_le_bytes());
    data.extend_from_slice(&2u32.to_le_bytes());
    data.extend_from_slice(&[0u8; 8]);
    data.extend_from_slice(blob);
    let info = inspect_tbl(&data).unwrap();
    assert_eq!(info.duplicate_strings, 1);
}

#[test]
fn no_prefix_panics() {
    let data = synthetic();
    for len in 0..=data.len() {
        let _ = inspect_tbl(&data[..len]);
    }
    // Every single-byte corruption is an answer, not a panic.
    for i in 0..data.len() {
        let mut mutated = data.clone();
        mutated[i] ^= 0xff;
        let _ = inspect_tbl(&mutated);
    }
}
