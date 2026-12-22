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

fn read_le<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N]> {
    data.get(at..at + N)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| Error::msg("skin file truncated"))
}
fn read_i16(data: &[u8], at: usize) -> Result<i16> {
    Ok(i16::from_le_bytes(read_le(data, at)?))
}
fn read_i32(data: &[u8], at: usize) -> Result<i32> {
    Ok(i32::from_le_bytes(read_le(data, at)?))
}
fn read_u32(data: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(read_le(data, at)?))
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
            let mut chunk = Chunk {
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
            chunk.data = payload.to_vec();
            chunks.push(chunk);
        }
        // `to_bytes` rewrites the table at offset 16, so a
        // payload overlapping the header/table region would
        // be overwritten by (or overwrite) the table on
        // re-save; overlapping payloads likewise clobber
        // each other, and 100k chunks aliasing one payload
        // would copy it 100k times. Duplicate ids make the
        // mesh's colors reference ambiguous. All three are
        // corrupt shapes no real .skin has — reject at parse
        // instead of silently corrupting on save.
        let table_end = 16 + chunks.len() * 16;
        let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(chunks.len());
        let mut ids = crate::util::FastSet::default();
        for chunk in &chunks {
            if !ids.insert(chunk.id) {
                return Err(Error::msg("corrupt .skin: duplicate chunk id"));
            }
            let start = chunk.offset as usize;
            let end = start + chunk.size as usize;
            if chunk.size > 0 && start < table_end {
                return Err(Error::msg("corrupt .skin: chunk overlaps chunk table"));
            }
            ranges.push((start, end));
        }
        ranges.sort_unstable();
        if ranges.windows(2).any(|w| w[1].0 < w[0].1) {
            return Err(Error::msg("corrupt .skin: overlapping chunks"));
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

    /// (vertex count, colors chunk id) from the mesh chunk header;
    /// the file's 0 id means "no colors chunk" and becomes `None`.
    fn mesh_info(&self) -> Result<(i32, Option<std::num::NonZeroI32>)> {
        let mesh = &self.chunks[self.mesh_index()].data;
        Ok((
            read_i32(mesh, 8)?,
            std::num::NonZeroI32::new(read_i32(mesh, 40)?),
        ))
    }

    /// Current hiding-group alpha byte, if a colors chunk exists.
    #[must_use]
    pub fn hiding_groups(&self) -> Option<u8> {
        let (_, colors_id) = self.mesh_info().ok()?;
        let colors_id = colors_id?.get();
        let chunk = self
            .chunks
            .iter()
            .find(|c| c.id == colors_id && c.chunk_type == CHUNK_COLORS)?;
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
        let Some(colors_id) = colors_id else {
            return self.add_colors_chunk(num_vertices, alpha);
        };
        let chunk = self
            .chunks
            .iter_mut()
            .find(|c| c.id == colors_id.get() && c.chunk_type == CHUNK_COLORS)
            .ok_or_else(|| Error::msg("colors chunk referenced but missing"))?;
        let needed = 24 + num_vertices as usize * 4;
        if chunk.data.len() < needed {
            return Err(Error::msg("colors chunk smaller than vertex count"));
        }
        // Word-wise read-modify-write (measured faster
        // than a byte-3 stride loop, which defeats
        // vectorisation): RGB preserved, alpha replaced.
        for vertex in chunk.data[24..needed].as_chunks_mut::<4>().0 {
            let color = u32::from_le_bytes(*vertex);
            let patched = (color & 0x00FF_FFFF) | (u32::from(alpha) << 24);
            vertex.copy_from_slice(&patched.to_le_bytes());
        }
        Ok(())
    }

    fn add_colors_chunk(&mut self, num_vertices: i32, alpha: u8) -> Result<()> {
        // New chunk table entry shifts every payload by 16 bytes.
        // Validate/compute before mutating: a failure below
        // must leave the file exactly as parsed.
        let mut new_id = 0i32;
        let mut last_end = 0i32;
        for chunk in &self.chunks {
            new_id = new_id.max(chunk.id);
            let shifted = chunk
                .offset
                .checked_add(16)
                .ok_or_else(|| Error::msg("corrupt .skin chunk offset"))?;
            last_end = last_end.max(
                shifted
                    .checked_add(chunk.size)
                    .ok_or_else(|| Error::msg("corrupt .skin chunk offset"))?,
            );
        }
        let new_id = new_id
            .checked_add(1)
            .ok_or_else(|| Error::msg("corrupt .skin chunk id"))?;
        // A lying vertex count must not turn into a multi-GB
        // allocation abort: reserve fallibly and error instead.
        let data_len = 24usize
            .checked_add(
                (num_vertices as usize)
                    .checked_mul(4)
                    .ok_or_else(|| Error::msg("corrupt mesh vertex count"))?,
            )
            .ok_or_else(|| Error::msg("corrupt mesh vertex count"))?;
        let size = i32::try_from(data_len).map_err(|_| Error::msg("corrupt mesh vertex count"))?;
        let mut data = Vec::new();
        data.try_reserve_exact(data_len)
            .map_err(|_| Error::msg("mesh vertex count too large"))?;
        for value in [0, 3, num_vertices, 4, 0, 0] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        let rgba = 0x00FF_FFFF | (u32::from(alpha) << 24);
        for _ in 0..num_vertices {
            data.extend_from_slice(&rgba.to_le_bytes());
        }
        for chunk in &mut self.chunks {
            chunk.offset += 16; // checked above
        }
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
        Ok(())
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
    groups.iter().enumerate().fold(
        0xFFu8,
        |a, (i, hidden)| if *hidden { a & !(1 << i) } else { a },
    )
}

#[must_use]
pub fn alpha_to_groups(alpha: u8) -> [bool; 8] {
    std::array::from_fn(|i| alpha & (1 << i) == 0)
}

#[cfg(test)]
mod tests;
