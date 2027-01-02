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

/// One DQT table header found in a JPEG header scan:
/// byte offset of its Pq/Tq byte and the values as stored.
struct JpegDqtTable {
    at: usize,
    precision: u8,
    id: u8,
    /// Bytes the table occupies in its segment (65 for
    /// 8-bit values, 129 for 16-bit) when that shape is
    /// provable from the segment remainder.
    width: Option<usize>,
}

/// Header scan shared by the DQT problem check and the
/// repair: DQT tables plus SOF component quant-table
/// references (byte offset, id as stored). Stops at SOS
/// (entropy data is never scanned) and at any malformed
/// segment boundary — a header we cannot walk is not
/// proven to have a DQT problem.
struct JpegHeaderScan {
    tables: Vec<JpegDqtTable>,
    /// SOF component quant-table references: (byte
    /// offset, id as stored).
    refs: Vec<(usize, u8)>,
}

fn jpeg_header_scan(bytes: &[u8]) -> Option<JpegHeaderScan> {
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut tables = Vec::new();
    let mut refs = Vec::new();
    let mut at = 2usize;
    loop {
        // Marker: FF, padding FFs, marker byte (not 00,
        // which is stuffed entropy data).
        if bytes.get(at) != Some(&0xff) {
            return Some(JpegHeaderScan { tables, refs });
        }
        let mut marker_at = at + 1;
        while bytes.get(marker_at) == Some(&0xff) {
            marker_at += 1;
        }
        let marker = *bytes.get(marker_at)?;
        at = marker_at + 1;
        match marker {
            // SOS: entropy data follows; EOI / stuffed byte.
            0xda | 0xd9 | 0x00 => return Some(JpegHeaderScan { tables, refs }),
            // Standalone markers carry no length.
            0xd8 | 0x01 | 0xd0..=0xd7 => continue,
            _ => {}
        }
        let len = usize::from(u16::from_be_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]));
        if len < 2 || at + len > bytes.len() {
            return Some(JpegHeaderScan { tables, refs });
        }
        let seg = at + 2;
        let seg_end = at + len;
        match marker {
            // DQT: one or more tables, each Pq/Tq + 64
            // values (128 bytes at 16-bit precision).
            0xdb => {
                let mut pos = seg;
                while pos < seg_end {
                    let header = bytes[pos];
                    let (precision, id) = (header >> 4, header & 0x0f);
                    let remaining = seg_end - pos;
                    let width = if precision == 1 && remaining >= 129 {
                        Some(129)
                    } else if remaining >= 65 {
                        // 65-byte remainder (or a multiple of
                        // it) is an 8-bit table whatever the
                        // precision nibble claims — the bogus
                        // shape shipped in the base game.
                        Some(65)
                    } else {
                        None
                    };
                    tables.push(JpegDqtTable {
                        at: pos,
                        precision,
                        id,
                        width,
                    });
                    match width {
                        Some(width) => pos += width,
                        None => break,
                    }
                }
            }
            // SOF0/1/2: precision, height, width, then per
            // component id, sampling, quant-table id.
            0xc0..=0xc2 if seg_end - seg >= 6 => {
                let components = usize::from(bytes[seg + 5]);
                for i in 0..components {
                    let tq_at = seg + 6 + i * 3 + 2;
                    if tq_at < seg_end {
                        refs.push((tq_at, bytes[tq_at]));
                    }
                }
            }
            _ => {}
        }
        at = seg_end;
    }
}

/// Why a JPEG's quantization tables are invalid, when the
/// header proves it: a DQT table with precision > 1 or
/// id > 3 (the base game ships one with id 15 — Qt calls
/// it "Bogus DQT index 15"), a table too short for its
/// claimed precision, or a component referencing a
/// quant table id > 3. `None` = no DQT problem found
/// (not a JPEG, or the header walk stopped early).
#[must_use]
pub fn jpeg_dqt_problem(bytes: &[u8]) -> Option<String> {
    let JpegHeaderScan { tables, refs } = jpeg_header_scan(bytes)?;
    for table in &tables {
        if table.precision > 1 {
            return Some(format!(
                "DQT table precision {} is invalid (0 or 1)",
                table.precision
            ));
        }
        if table.id > 3 {
            return Some(format!("DQT table id {} is invalid (0..=3)", table.id));
        }
        if table.width.is_none() {
            return Some("DQT segment ends inside a quantization table".to_owned());
        }
        if table.precision == 1 && table.width == Some(65) {
            return Some("DQT table claims 16-bit precision but holds only 64 values".to_owned());
        }
    }
    for (_, id) in &refs {
        if *id > 3 {
            return Some(format!(
                "component references quantization table id {id} (0..=3)"
            ));
        }
    }
    None
}

/// Repair a bogus-DQT JPEG in memory for preview: rewrite
/// each invalid table header to 8-bit precision with a
/// valid id (the id components reference, else the
/// smallest unused), and remap component references to
/// match. Only the header bytes change; entropy data is
/// untouched and the file on disk is never written. `None`
/// when there is nothing provably repairable.
fn repair_jpeg_dqt(bytes: &[u8]) -> Option<Vec<u8>> {
    let JpegHeaderScan { tables, refs } = jpeg_header_scan(bytes)?;
    jpeg_dqt_problem(bytes)?;
    let mut out = bytes.to_vec();
    let mut remap: Vec<(u8, u8)> = Vec::new();
    let mut used: Vec<u8> = tables
        .iter()
        .filter(|t| t.id <= 3 && t.precision <= 1 && t.width.is_some())
        .map(|t| t.id)
        .collect();
    for table in &tables {
        let bogus = table.precision > 1
            || table.id > 3
            || (table.precision == 1 && table.width == Some(65));
        if !bogus || table.width != Some(65) {
            continue;
        }
        // Prefer an id a component references that no valid
        // table provides; else smallest unused.
        let new_id = refs
            .iter()
            .map(|(_, id)| *id)
            .find(|id| *id <= 3 && !used.contains(id))
            .or_else(|| (0..=3).find(|id| !used.contains(id)))?;
        out[table.at] = new_id; // precision 0, valid id
        used.push(new_id);
        if table.id > 3 {
            remap.push((table.id, new_id));
        }
    }
    for (at, id) in &refs {
        if *id > 3 {
            let new_id = remap
                .iter()
                .find(|(old, _)| old == id)
                .map(|(_, new)| *new)
                .or_else(|| used.first().copied())?;
            out[*at] = new_id;
        }
    }
    (out != bytes).then_some(out)
}

/// Decode a raster texture (.tif/.tiff/.png/…) to RGBA8
/// for the Textures preview. Float TIFFs tonemap like
/// HDR DDS instead of clipping.
pub fn decode_raster(bytes: &[u8]) -> Result<Rgba> {
    let img = match image::load_from_memory(bytes) {
        Ok(img) => img,
        Err(first) => {
            // Tolerant JPEG path: the base game ships a
            // JPEG with a bogus DQT header (id 15, 16-bit
            // precision claimed over 64 values) that strict
            // decoders refuse. Repair the header bytes in
            // memory and retry; the file is never written.
            let repaired =
                repair_jpeg_dqt(bytes).and_then(|fixed| image::load_from_memory(&fixed).ok());
            match repaired {
                Some(img) => img,
                None => {
                    return Err(TexError::msg(match jpeg_dqt_problem(bytes) {
                        Some(problem) => format!(
                            concat!(
                                "cannot decode image: the JPEG file itself has an invalid DQT ",
                                "(quantization table) segment — {problem}; the game ships it ",
                                "this way, hex/raw still work"
                            ),
                            problem = problem
                        ),
                        None => format!("cannot decode image: {first}"),
                    }));
                }
            }
        }
    };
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
