//! Plain DDS <-> RGBA8 helpers.
use crate::tex::{Result, TexError};
use rusty_dds::{Dds, DecodeContent, EncodeLayout, SubresourceId};

/// Largest DDS payload we are willing to load (guards against hostile headers).
pub const MAX_DDS_BYTES: usize = 1 << 30;

pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl std::fmt::Debug for Rgba {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rgba")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("pixels_len", &self.pixels.len())
            .finish()
    }
}

/// Decode mip 0 (layer 0, face 0) of any supported DDS to RGBA8.
pub fn decode_dds(bytes: &[u8]) -> Result<Rgba> {
    let dds = Dds::read_limited(bytes, MAX_DDS_BYTES)?;
    decode_dds_obj(&dds)
}

pub fn decode_dds_obj(dds: &Dds) -> Result<Rgba> {
    let id = SubresourceId::new(0, 0, 0);
    // SNORM channels wrap through the 8-bit path; remap via f32 instead
    if matches!(
        dds.decode_content(),
        Ok(DecodeContent::Bc4SNorm | DecodeContent::Bc5SNorm)
    ) {
        let f = dds.decode_rgba_f32(id)?;
        let mut pixels = Vec::with_capacity(f.pixels.len());
        for px in f.pixels.chunks_exact(4) {
            let map = |v: f32| ((v.clamp(-1.0, 1.0) + 1.0) * 127.5).round() as u8;
            pixels.extend_from_slice(&[map(px[0]), map(px[1]), 128, 255]);
        }
        return Ok(Rgba {
            width: f.width,
            height: f.height,
            pixels,
        });
    }
    let mut img = dds.decode_rgba8(id)?;
    // BC4 is single-channel: present as grey, not red
    if matches!(dds.decode_content(), Ok(DecodeContent::Bc4UNorm)) {
        for px in img.pixels.chunks_exact_mut(4) {
            px[1] = px[0];
            px[2] = px[0];
            px[3] = 255;
        }
    }
    Ok(Rgba {
        width: img.width,
        height: img.height,
        pixels: img.pixels,
    })
}

/// Decode a DDS file, assembling KCD split parts (`.dds.1..N`) when present.
pub fn decode_dds_file(path: &std::path::Path) -> Result<Rgba> {
    match crate::tex::kcd::load(path) {
        Ok(tex) => decode_dds_obj(&tex.color),
        Err(_) => decode_dds(&std::fs::read(path)?),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Bc1,
    Bc3,
    Bc5,
    Bc7,
    Rgba8,
    Bc4,
}

impl Target {
    /// Stable numbering shared with `NativeTex.java`.
    #[must_use]
    pub const fn from_id(id: i32) -> Option<Self> {
        Some(match id {
            0 => Target::Bc1,
            1 => Target::Bc3,
            2 => Target::Bc5,
            3 => Target::Bc7,
            4 => Target::Rgba8,
            5 => Target::Bc4,
            _ => return None,
        })
    }
    const fn content(self) -> DecodeContent {
        match self {
            Target::Bc1 => DecodeContent::Bc1,
            Target::Bc3 => DecodeContent::Bc3,
            Target::Bc5 => DecodeContent::Bc5UNorm,
            Target::Bc7 => DecodeContent::Bc7,
            Target::Rgba8 => DecodeContent::Rgba8,
            Target::Bc4 => DecodeContent::Bc4UNorm,
        }
    }
}

/// Encode tightly packed RGBA8 into a DDS file (with a full mip chain when `mips`).
pub fn encode_dds(
    rgba: &[u8],
    width: u32,
    height: u32,
    target: Target,
    mips: bool,
) -> Result<Vec<u8>> {
    if width == 0 || height == 0 {
        return Err(TexError::msg("image has zero size"));
    }
    if rgba.len() as u64 != width as u64 * height as u64 * 4 {
        return Err(TexError::msg(format!(
            "pixel buffer is {} bytes, expected {}x{}x4",
            rgba.len(),
            width,
            height
        )));
    }
    let mut layout = EncodeLayout::flat_2d(target.content(), width, height);
    if mips {
        layout.mipmap_levels = 32 - width.max(height).leading_zeros();
    }
    let dds = Dds::encode_from_rgba8(rgba, layout)?;
    let mut out = Vec::new();
    dds.write(&mut out)?;
    Ok(out)
}

/// Like [`encode_dds`], but tags colour formats as sRGB (game diffuse /
/// emissive / icon textures are sRGB-tagged; UNORM renders washed out).
pub fn encode_dds_srgb(
    rgba: &[u8],
    width: u32,
    height: u32,
    target: Target,
    mips: bool,
) -> Result<Vec<u8>> {
    let bytes = encode_dds(rgba, width, height, target, mips)?;
    let mut dds = Dds::read_limited(bytes.as_slice(), MAX_DDS_BYTES)?;
    if let Some(h10) = &mut dds.header10 {
        use rusty_dds::DxgiFormat::*;
        h10.dxgi_format = match h10.dxgi_format {
            BC1_UNorm => BC1_UNorm_sRGB,
            BC2_UNorm => BC2_UNorm_sRGB,
            BC3_UNorm => BC3_UNorm_sRGB,
            BC7_UNorm => BC7_UNorm_sRGB,
            R8G8B8A8_UNorm => R8G8B8A8_UNorm_sRGB,
            other => other,
        };
    }
    let mut out = Vec::new();
    dds.write(&mut out)?;
    Ok(out)
}
