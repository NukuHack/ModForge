//! Plain DDS <-> RGBA8 helpers.
use crate::tex::{Result, TexError};
use rusty_dds::{Dds, DdsBase, DdsView, DecodeContent, EncodeLayout, SubresourceId};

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
    // Zero-copy view: read_limited would copy the whole payload
    // (icons decode through here at load). Cap preserved.
    if bytes.len() > MAX_DDS_BYTES + 148 {
        return Err(TexError::msg("DDS payload too large"));
    }
    decode_dds_obj(&DdsView::parse(bytes)?)
}

pub fn decode_dds_obj<D: AsRef<[u8]>>(dds: &DdsBase<D>) -> Result<Rgba> {
    let id = SubresourceId::new(0, 0, 0);
    // SNORM channels wrap through the 8-bit path; remap via f32 instead
    if matches!(
        dds.decode_content(),
        Ok(DecodeContent::Bc4SNorm | DecodeContent::Bc5SNorm)
    ) {
        let f = dds.decode_rgba_f32(id)?;
        let mut pixels = Vec::with_capacity(f.pixels.len());
        for px in f.pixels.as_chunks::<4>().0 {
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
        for px in img.pixels.as_chunks_mut::<4>().0 {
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
    if rgba.len() as u64 != u64::from(width) * u64::from(height) * 4 {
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
    let mut out = Vec::with_capacity(148 + dds.data.len());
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
    let mut bytes = encode_dds(rgba, width, height, target, mips)?;
    // DX10 header: fourCC at 84, dxgiFormat (u32 LE) at 128. The sRGB
    // twin of each colour format below is exactly UNorm + 1
    // (R8G8B8A8 28->29, BC1 71->72, BC2 74->75, BC3 77->78, BC7 98->99),
    // so patch in place instead of re-parsing and re-writing the payload.
    if bytes.len() >= 148 && &bytes[84..88] == b"DX10" {
        let fmt = u32::from_le_bytes(bytes[128..132].try_into().unwrap_or_default());
        if matches!(fmt, 28 | 71 | 74 | 77 | 98) {
            bytes[128..132].copy_from_slice(&(fmt + 1).to_le_bytes());
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusty_dds::DxgiFormat::*;

    #[test]
    fn srgb_patch_tags_colour_formats_only() {
        let px = [255u8; 4 * 4 * 4];
        for (target, want) in [
            (Target::Bc1, BC1_UNorm_sRGB),
            (Target::Bc3, BC3_UNorm_sRGB),
            (Target::Bc7, BC7_UNorm_sRGB),
            (Target::Rgba8, R8G8B8A8_UNorm_sRGB),
            (Target::Bc5, BC5_UNorm),
            (Target::Bc4, BC4_UNorm),
        ] {
            let bytes = encode_dds_srgb(&px, 4, 4, target, false).unwrap();
            let dds = Dds::read_limited(bytes.as_slice(), MAX_DDS_BYTES).unwrap();
            assert_eq!(dds.get_dxgi_format(), Some(want), "{target:?}");
        }
    }
}
