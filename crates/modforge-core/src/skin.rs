//! CryEngine `.skin` model files: hiding-group patching.
//!
//! Port of Kamzik123/KCD2HidingGroupsEditor (MIT): the vertex-color
//! alpha byte of a skinned mesh encodes 8 hiding groups — which body
//! parts are hidden when the clothing piece is equipped. A cleared bit
//! means the group is hidden. Meshes without a vertex-color chunk get
//! one generated (white RGB, alpha = hiding groups).

use crate::error::{Error, Result};

pub const MAGIC: u32 = 0x6843_7243; // "CrCh"
pub const VERSION: i32 = 0x746;
const CHUNK_MESH: i16 = 0x1000;
const CHUNK_COLORS: i16 = 0x1016;

#[derive(Debug, Clone)]
struct Chunk {
    chunk_type: i16,
    version: i16,
    id: i32,
    size: i32,
    offset: i32,
    data: Vec<u8>,
}

/// A parsed `.skin` file (chunk table + chunk payloads).
#[derive(Debug, Clone)]
pub struct SkinFile {
    chunks: Vec<Chunk>,
}

fn read_i16(data: &[u8], at: usize) -> Result<i16> {
    let bytes = data
        .get(at..at + 2)
        .ok_or_else(|| Error::msg("skin file truncated"))?;
    Ok(i16::from_le_bytes([bytes[0], bytes[1]]))
}
fn read_i32(data: &[u8], at: usize) -> Result<i32> {
    let bytes = data
        .get(at..at + 4)
        .ok_or_else(|| Error::msg("skin file truncated"))?;
    Ok(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}
fn read_u32(data: &[u8], at: usize) -> Result<u32> {
    Ok(read_i32(data, at)? as u32)
}

impl SkinFile {
    pub fn parse(data: &[u8]) -> Result<SkinFile> {
        if read_u32(data, 0)? != MAGIC {
            return Err(Error::msg("incorrect file format (not a .skin file)"));
        }
        if read_i32(data, 4)? != VERSION {
            return Err(Error::msg("incorrect .skin file version"));
        }
        let chunk_count = read_i32(data, 8)?;
        let table_offset = read_i32(data, 12)?;
        if !(0..=100_000).contains(&chunk_count) || table_offset < 0 {
            return Err(Error::msg("corrupt .skin chunk table"));
        }
        let mut chunks = Vec::new();
        for i in 0..chunk_count as usize {
            let at = table_offset as usize + i * 16;
            let chunk = Chunk {
                chunk_type: read_i16(data, at)?,
                version: read_i16(data, at + 2)?,
                id: read_i32(data, at + 4)?,
                size: read_i32(data, at + 8)?,
                offset: read_i32(data, at + 12)?,
                data: Vec::new(),
            };
            if chunk.size < 0 || chunk.offset < 0 {
                return Err(Error::msg("corrupt .skin chunk"));
            }
            let start = chunk.offset as usize;
            let end = start + chunk.size as usize;
            let payload = data
                .get(start..end)
                .ok_or_else(|| Error::msg("skin chunk outside file"))?;
            chunks.push(Chunk {
                data: payload.to_vec(),
                ..chunk
            });
        }
        if !chunks.iter().any(|c| c.chunk_type == CHUNK_MESH) {
            return Err(Error::msg("could not find mesh chunk"));
        }
        Ok(SkinFile { chunks })
    }

    fn mesh_index(&self) -> usize {
        self.chunks
            .iter()
            .position(|c| c.chunk_type == CHUNK_MESH)
            .unwrap_or(0) // parse guarantees a mesh chunk
    }

    /// (vertex count, colors chunk id or 0) from the mesh chunk header.
    fn mesh_info(&self) -> Result<(i32, i32)> {
        let mesh = &self.chunks[self.mesh_index()].data;
        Ok((read_i32(mesh, 8)?, read_i32(mesh, 40)?))
    }

    /// Current hiding-group alpha byte, if a colors chunk exists.
    #[must_use]
    pub fn hiding_groups(&self) -> Option<u8> {
        let (_, colors_id) = self.mesh_info().ok()?;
        if colors_id == 0 {
            return None;
        }
        let chunk = self.chunks.iter().find(|c| c.id == colors_id)?;
        let first = read_u32(&chunk.data, 24).ok()?;
        u8::try_from(first >> 24).ok()
    }

    /// Set the vertex-color alpha byte on every vertex (RGB preserved),
    /// generating a colors chunk first when the mesh has none.
    pub fn patch_hiding_groups(&mut self, alpha: u8) -> Result<()> {
        let (num_vertices, colors_id) = self.mesh_info()?;
        if num_vertices < 0 {
            return Err(Error::msg("corrupt mesh vertex count"));
        }
        if colors_id == 0 {
            self.add_colors_chunk(num_vertices, alpha);
            return Ok(());
        }
        let chunk = self
            .chunks
            .iter_mut()
            .find(|c| c.id == colors_id)
            .ok_or_else(|| Error::msg("colors chunk referenced but missing"))?;
        let needed = 24 + num_vertices as usize * 4;
        if chunk.data.len() < needed {
            return Err(Error::msg("colors chunk smaller than vertex count"));
        }
        for i in 0..num_vertices as usize {
            let at = 24 + i * 4;
            let color = read_u32(&chunk.data, at)?;
            let patched = (color & 0x00FF_FFFF) | (u32::from(alpha) << 24);
            chunk.data[at..at + 4].copy_from_slice(&patched.to_le_bytes());
        }
        Ok(())
    }

    fn add_colors_chunk(&mut self, num_vertices: i32, alpha: u8) {
        // New chunk table entry shifts every payload by 16 bytes.
        let mut new_id = 0;
        let mut last_end = 0;
        for chunk in &mut self.chunks {
            new_id = new_id.max(chunk.id);
            chunk.offset += 16;
            last_end = last_end.max(chunk.offset + chunk.size);
        }
        new_id += 1;
        let mut data = Vec::with_capacity(24 + num_vertices as usize * 4);
        for value in [0, 3, num_vertices, 4, 0, 0] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        let rgba = 0x00FF_FFFF | (u32::from(alpha) << 24);
        for _ in 0..num_vertices {
            data.extend_from_slice(&rgba.to_le_bytes());
        }
        let size = i32::try_from(data.len()).unwrap_or(i32::MAX);
        self.chunks.push(Chunk {
            chunk_type: CHUNK_COLORS,
            version: 0x800,
            id: new_id,
            size,
            offset: last_end,
            data,
        });
        let mesh = self.mesh_index();
        self.chunks[mesh].data[40..44].copy_from_slice(&new_id.to_le_bytes());
    }

    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let end = self
            .chunks
            .iter()
            .map(|c| c.offset as usize + c.size as usize)
            .max()
            .unwrap_or(16);
        let mut out = vec![0u8; end.max(16 + self.chunks.len() * 16)];
        out[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        out[4..8].copy_from_slice(&VERSION.to_le_bytes());
        let count = i32::try_from(self.chunks.len()).unwrap_or(i32::MAX);
        out[8..12].copy_from_slice(&count.to_le_bytes());
        out[12..16].copy_from_slice(&16i32.to_le_bytes());
        for (i, chunk) in self.chunks.iter().enumerate() {
            let at = 16 + i * 16;
            out[at..at + 2].copy_from_slice(&chunk.chunk_type.to_le_bytes());
            out[at + 2..at + 4].copy_from_slice(&chunk.version.to_le_bytes());
            out[at + 4..at + 8].copy_from_slice(&chunk.id.to_le_bytes());
            out[at + 8..at + 12].copy_from_slice(&chunk.size.to_le_bytes());
            out[at + 12..at + 16].copy_from_slice(&chunk.offset.to_le_bytes());
            let start = chunk.offset as usize;
            out[start..start + chunk.data.len()].copy_from_slice(&chunk.data);
        }
        out
    }
}

/// Hiding-group checkboxes to alpha byte: a checked group is hidden,
/// i.e. its bit is cleared (matches the original editor).
#[must_use]
pub fn groups_to_alpha(groups: [bool; 8]) -> u8 {
    let mut alpha = 0xFFu8;
    for (i, hidden) in groups.iter().enumerate() {
        if *hidden {
            alpha &= !(1 << i);
        }
    }
    alpha
}

#[must_use]
pub fn alpha_to_groups(alpha: u8) -> [bool; 8] {
    let mut groups = [false; 8];
    for (i, group) in groups.iter_mut().enumerate() {
        *group = alpha & (1 << i) == 0;
    }
    groups
}

#[cfg(test)]
mod tests {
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
}
