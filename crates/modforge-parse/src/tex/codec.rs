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
    decode_dds_mip_obj(dds, 0)
}

/// Decode one mip level (layer 0, face 0) to RGBA8 — the
/// preview's mip selector; mip 0 is [`decode_dds_obj`].
pub fn decode_dds_mip_obj<D: AsRef<[u8]>>(dds: &DdsBase<D>, mip: u32) -> Result<Rgba> {
    let id = SubresourceId::new(mip, 0, 0);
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
    let mut img = match dds.decode_rgba8(id) {
        Ok(img) => img,
        Err(e) => {
            // BC6H / float / 16-bit formats (cubemap env
            // probes are BC6H) have no RGBA8 path; decode
            // f32 and tonemap for preview instead of
            // refusing. Genuinely unknown formats keep the
            // original error, now with format/dimensions.
            let Ok(f) = dds.decode_rgba_f32(id) else {
                return Err(TexError::msg(format!("DDS error: {e} ({})", dds_info(dds))));
            };
            return Ok(tonemap_f32(f.width, f.height, &f.pixels));
        }
    };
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

/// Human format summary for preview notes/errors:
/// `BC6H_UF16 · 256×256 · 9 mips · cubemap (6 faces)`.
#[must_use]
pub fn dds_info<D: AsRef<[u8]>>(dds: &DdsBase<D>) -> String {
    let format = if let Some(f) = dds.get_dxgi_format() {
        format!("{f:?}")
    } else if let Some(f) = dds.get_d3d_format() {
        format!("{f:?}")
    } else {
        "unknown format".to_owned()
    };
    let mut out = format!(
        "{format} · {}×{} · {} mip(s)",
        dds.get_width(),
        dds.get_height(),
        dds.get_num_mipmap_levels()
    );
    let layers = dds.get_num_array_layers();
    if layers > 1 {
        use std::fmt::Write as _;
        let _ = write!(out, " · {layers} layer(s)/face(s)");
    }
    if dds.get_depth() > 1 {
        use std::fmt::Write as _;
        let _ = write!(out, " · depth {}", dds.get_depth());
    }
    out
}

/// Float pixels to preview RGBA8: HDR values (>1, env
/// probes) get Reinhard + gamma so they don't clip to
/// white; LDR float/16-bit values clamp directly.
fn tonemap_f32(width: u32, height: u32, floats: &[f32]) -> Rgba {
    let hdr = floats.iter().any(|v| *v > 1.0);
    let map = |v: f32| {
        let v = if v.is_finite() { v.max(0.0) } else { 0.0 };
        let v = if hdr {
            (v / (1.0 + v)).powf(1.0 / 2.2)
        } else {
            v.min(1.0)
        };
        (v * 255.0).round() as u8
    };
    let mut pixels = Vec::with_capacity(floats.len());
    for px in floats.as_chunks::<4>().0 {
        pixels.extend_from_slice(&[map(px[0]), map(px[1]), map(px[2]), map(px[3])]);
    }
    Rgba {
        width,
        height,
        pixels,
    }
}

/// Decode a raster texture (.tif/.tiff/.png/…) to RGBA8
/// for the Textures preview. Float TIFFs tonemap like
/// HDR DDS instead of clipping.
pub fn decode_raster(bytes: &[u8]) -> Result<Rgba> {
    let img = image::load_from_memory(bytes)
        .map_err(|e| TexError::msg(format!("cannot decode image: {e}")))?;
    use image::GenericImageView as _;
    let (width, height) = img.dimensions();
    if u64::from(width) * u64::from(height) > 256 * 1024 * 1024 {
        return Err(TexError::msg(format!(
            "image {width}×{height} too large to preview"
        )));
    }
    Ok(match img {
        image::DynamicImage::ImageRgba8(buf) => Rgba {
            width,
            height,
            pixels: buf.into_raw(),
        },
        image::DynamicImage::ImageRgba32F(buf) => tonemap_f32(width, height, &buf.into_raw()),
        image::DynamicImage::ImageRgb32F(buf) => {
            let floats: Vec<f32> = buf
                .into_raw()
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 1.0])
                .collect();
            tonemap_f32(width, height, &floats)
        }
        img => Rgba {
            width,
            height,
            pixels: img.to_rgba8().into_raw(),
        },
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

/// Every mip level decoded, largest first (preview mip
/// selector). A level that fails to decode stops the list
/// there instead of failing the whole preview: the levels
/// above it are still honest pixels.
pub fn decode_dds_mips_obj<D: AsRef<[u8]>>(dds: &DdsBase<D>) -> Result<Vec<Rgba>> {
    let count = dds.get_num_mipmap_levels().max(1);
    let mut out = Vec::with_capacity(count as usize);
    for mip in 0..count {
        match decode_dds_mip_obj(dds, mip) {
            Ok(rgba) => out.push(rgba),
            Err(e) if mip == 0 => return Err(e),
            Err(_) => break,
        }
    }
    Ok(out)
}

/// Preview channel isolation. `Rgba` is the texture as-is
/// (alpha over the checkerboard); single channels render
/// opaque so their values read exactly (`A` as grey).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChannelView {
    #[default]
    Rgba,
    R,
    G,
    B,
    A,
}

impl ChannelView {
    pub const ALL: [Self; 5] = [Self::Rgba, Self::R, Self::G, Self::B, Self::A];
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            ChannelView::Rgba => "RGBA",
            ChannelView::R => "R",
            ChannelView::G => "G",
            ChannelView::B => "B",
            ChannelView::A => "A",
        }
    }
    /// Transform RGBA8 pixels for display. `Rgba` borrows
    /// (no copy on the common path); single channels
    /// allocate one transformed copy.
    #[must_use]
    pub fn apply<'a>(&self, pixels: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
        let channel = match self {
            ChannelView::Rgba => return std::borrow::Cow::Borrowed(pixels),
            ChannelView::R => 0,
            ChannelView::G => 1,
            ChannelView::B => 2,
            ChannelView::A => 3,
        };
        let mut out = Vec::with_capacity(pixels.len());
        for px in pixels.as_chunks::<4>().0 {
            let v = px[channel];
            if channel == 3 {
                out.extend_from_slice(&[v, v, v, 255]);
            } else {
                let mut rgb = [0, 0, 0, 255];
                rgb[channel] = v;
                out.extend_from_slice(&rgb);
            }
        }
        std::borrow::Cow::Owned(out)
    }
}

#[cfg(test)]
mod tests;
