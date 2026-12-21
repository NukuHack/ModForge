//! Tests for `skin` (split out of `skin.rs` for readability).

use super::*;

fn synthetic_skin(with_colors: bool) -> Vec<u8> {
    // mesh chunk: 44+ bytes, vertex count at 8, colors id at 40
    let mut mesh = vec![0u8; 48];
    mesh[8..12].copy_from_slice(&3i32.to_le_bytes());
    if with_colors {
        mesh[40..44].copy_from_slice(&2i32.to_le_bytes());
    }
    let mut chunks = vec![(CHUNK_MESH, 0x800i16, 1i32, mesh)];
    if with_colors {
        let mut colors = vec![0u8; 24];
        for rgb in [0x0011_2233u32, 0x0044_5566, 0x0077_8899] {
            colors.extend_from_slice(&(rgb | 0xFF00_0000).to_le_bytes());
        }
        chunks.push((CHUNK_COLORS, 0x800, 2, colors));
    }
    let mut offset = 16 + chunks.len() * 16;
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC.to_le_bytes());
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&i32::try_from(chunks.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&16i32.to_le_bytes());
    for (ty, ver, id, data) in &chunks {
        out.extend_from_slice(&ty.to_le_bytes());
        out.extend_from_slice(&ver.to_le_bytes());
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&i32::try_from(data.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&i32::try_from(offset).unwrap().to_le_bytes());
        offset += data.len();
    }
    for (_, _, _, data) in &chunks {
        out.extend_from_slice(data);
    }
    out
}

#[test]
fn patch_existing_colors_preserves_rgb() {
    let mut skin = SkinFile::parse(&synthetic_skin(true)).unwrap();
    assert_eq!(skin.hiding_groups(), Some(0xFF));
    skin.patch_hiding_groups(0xFE).unwrap();
    let reparsed = SkinFile::parse(&skin.to_bytes()).unwrap();
    assert_eq!(reparsed.hiding_groups(), Some(0xFE));
    let colors = &reparsed.chunks[1].data;
    assert_eq!(read_u32(colors, 24).unwrap(), 0xFE11_2233);
    assert_eq!(read_u32(colors, 32).unwrap(), 0xFE77_8899);
}

#[test]
fn generates_colors_chunk_when_missing() {
    let mut skin = SkinFile::parse(&synthetic_skin(false)).unwrap();
    assert_eq!(skin.hiding_groups(), None);
    skin.patch_hiding_groups(0xFA).unwrap();
    let reparsed = SkinFile::parse(&skin.to_bytes()).unwrap();
    assert_eq!(reparsed.hiding_groups(), Some(0xFA));
    assert_eq!(reparsed.chunks.len(), 2);
    let colors = &reparsed.chunks[1].data;
    assert_eq!(read_u32(colors, 24).unwrap(), 0xFAFF_FFFF);
    // patching again reuses the generated chunk
    let mut again = reparsed;
    again.patch_hiding_groups(0x00).unwrap();
    assert_eq!(again.chunks.len(), 2);
    assert_eq!(again.hiding_groups(), Some(0x00));
}

#[test]
fn rejects_garbage() {
    let _ = SkinFile::parse(b"nope").unwrap_err();
    let _ = SkinFile::parse(&[0u8; 64]).unwrap_err();
}

#[test]
fn rejects_overlapping_and_duplicate_chunks() {
    // Payload aliasing the mesh chunk: re-save would
    // clobber one with the other.
    let mut bytes = synthetic_skin(true);
    // Second chunk table entry (at 32): point its payload
    // at the mesh payload (offset field at 32+12).
    let mesh_offset = read_i32(&bytes, 16 + 12).unwrap();
    bytes[44..48].copy_from_slice(&mesh_offset.to_le_bytes());
    assert!(SkinFile::parse(&bytes).is_err(), "overlapping chunks");
    // Duplicate chunk id: colors reference ambiguous.
    let mut bytes = synthetic_skin(true);
    bytes[36..40].copy_from_slice(&1i32.to_le_bytes());
    assert!(SkinFile::parse(&bytes).is_err(), "duplicate id");
    // Payload inside the chunk table region.
    let mut bytes = synthetic_skin(false);
    bytes[28..32].copy_from_slice(&16i32.to_le_bytes());
    assert!(SkinFile::parse(&bytes).is_err(), "table overlap");
}

#[test]
fn group_alpha_round_trip() {
    assert_eq!(
        groups_to_alpha([true, false, false, false, false, false, false, false]),
        0xFE
    );
    assert_eq!(groups_to_alpha([false; 8]), 0xFF);
    assert_eq!(groups_to_alpha([true; 8]), 0x00);
    for alpha in [0x00u8, 0xFE, 0xFA, 0x55, 0xFF] {
        assert_eq!(groups_to_alpha(alpha_to_groups(alpha)), alpha);
    }
}
