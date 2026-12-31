//! KCD texture -> TIFF (+ optional raw DDS / separate gloss map).
//!
//! Behaviour follows `KCDTextureExporter` so existing modding workflows keep working:
//!  * BC5 normal maps: Z is reconstructed and the result is written as a 32-bit float TIFF
//!    (channel order / 2.2 packing identical to the reference tool).
//!  * `*_id` textures: stay bit-exact (no float round trip).
//!  * Everything else: 8-bit RGBA TIFF.
//!  * Alpha companion (`.a`): merged into the alpha channel, or written to `<stem>_alpha.tif`.
use crate::tex::kcd::{self, suffixed, KcdTexture};
use crate::tex::{Result, TexError};
use crate::util::same_path;
use rusty_dds::{Dds, DecodeContent, SubresourceId};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use tiff::encoder::{colortype, TiffEncoder};

/// Where converted output goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Output {
    #[default]
    BesideInput,
    Dir(PathBuf),
    File(PathBuf),
}

/// Image format the exporter writes (and the importer reads).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageFormat {
    #[default]
    Tiff,
    Png,
    Tga,
}

impl ImageFormat {
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            ImageFormat::Tiff => "tif",
            ImageFormat::Png => "png",
            ImageFormat::Tga => "tga",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub save_raw_dds: bool,
    pub separate_gloss: bool,
    pub delete_sources: bool,
    pub output: Output,
    pub format: ImageFormat,
    /// Manual import profile; `None` detects from the
    /// destination texture name's suffix.
    pub profile: Option<crate::image::FormatProfile>,
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    crate::util::write_atomic(path, bytes).map_err(|e| TexError::msg(e.to_string()))
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map_or_else(|| "texture".into(), |s| s.to_string_lossy().into_owned())
}

/// Direct `tiff` encoder, deliberately not `image`'s bundled
/// one: measured 2026-12-31 on synthetic Gray8/RGBA8/
/// RGBA32Float exports (1×1…255×17), `image`'s encoder writes
/// 12 extra bytes — an added Predictor tag (317) in the IFD,
/// shifting every strip — so output is not byte/tag-identical
/// for any colour type ModForge writes. Keep the direct
/// dependency until that tag can be suppressed upstream.
fn encode_tiff<F: FnOnce(&mut TiffEncoder<&mut Cursor<Vec<u8>>>) -> Result<()>>(
    f: F,
) -> Result<Vec<u8>> {
    // Encode in memory, then atomic write: a disk-full error is
    // reported instead of leaving a truncated TIFF (BufWriter drop
    // swallows it). `&mut Cursor` is already Write + Seek, so the
    // encoder borrows the buffer and hands it back on drop — no
    // Rc<RefCell<..>> needed to recover it.
    let mut cursor = Cursor::new(Vec::new());
    f(&mut TiffEncoder::new(&mut cursor)?)?;
    Ok(cursor.into_inner())
}

fn encode_png<P>(w: u32, h: u32, pixels: &[P::Subpixel]) -> Result<Vec<u8>>
where
    P: image::PixelWithColorType,
    P::Subpixel: image::Primitive,
    [P::Subpixel]: image::EncodableLayout,
{
    let img = image::ImageBuffer::<P, _>::from_raw(w, h, pixels)
        .ok_or_else(|| TexError::msg("decoded DDS has inconsistent size"))?;
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png)
        .map_err(|e| TexError::msg(e.to_string()))?;
    Ok(buf.into_inner())
}

/// Float normal data as 16-bit PNG (PNG has no float; 16-bit keeps the
/// packed values precise enough to import back).
fn encode_png_rgba_f32(w: u32, h: u32, pixels: &[f32]) -> Result<Vec<u8>> {
    let px16: Vec<u16> = pixels
        .iter()
        .map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16)
        .collect();
    encode_png::<image::Rgba<u16>>(w, h, &px16)
}

fn encode_tga(w: u32, h: u32, pixels: &[u8], color: image::ExtendedColorType) -> Result<Vec<u8>> {
    use image::ImageEncoder as _;
    let mut buf = Vec::new();
    image::codecs::tga::TgaEncoder::new(&mut buf)
        .write_image(pixels, w, h, color)
        .map_err(|e| TexError::msg(e.to_string()))?;
    Ok(buf)
}

/// Encode plain RGBA8 as PNG/TGA/TIFF (raster-texture
/// export; DDS sets go through [`encode_export`] so normal
/// float packing and gloss merging survive).
pub fn encode_raster(rgba: &crate::tex::codec::Rgba, format: ImageFormat) -> Result<Vec<u8>> {
    match format {
        ImageFormat::Tiff => encode_tiff(|e| {
            Ok(e.write_image::<colortype::RGBA8>(rgba.width, rgba.height, &rgba.pixels)?)
        }),
        ImageFormat::Png => encode_png::<image::Rgba<u8>>(rgba.width, rgba.height, &rgba.pixels),
        ImageFormat::Tga => encode_tga(
            rgba.width,
            rgba.height,
            &rgba.pixels,
            image::ExtendedColorType::Rgba8,
        ),
    }
}

/// Folder outputs land in: the explicit dir, a single file's parent,
/// or beside the input.
fn output_dir(opts: &Options, input: &Path) -> PathBuf {
    let anchor = match &opts.output {
        Output::Dir(d) => return d.clone(),
        Output::File(f) => f,
        Output::BesideInput => input,
    };
    anchor
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

/// Red channel of an alpha/gloss texture as 8-bit, resampled (nearest) to `w`x`h` if needed.
fn alpha_plane(a: &Dds, w: u32, h: u32) -> Result<Vec<u8>> {
    let img = crate::tex::codec::decode_dds_obj(a)?;
    if img.width == w && img.height == h {
        return Ok(img.pixels.as_chunks::<4>().0.iter().map(|p| p[0]).collect());
    }
    let mut out = Vec::with_capacity((u64::from(w) * u64::from(h)) as usize);
    for y in 0..h {
        let sy = (u64::from(y) * u64::from(img.height) / u64::from(h)) as usize;
        for x in 0..w {
            let sx = (u64::from(x) * u64::from(img.width) / u64::from(w)) as usize;
            out.push(img.pixels[(sy * img.width as usize + sx) * 4]);
        }
    }
    Ok(out)
}

/// Port of the reference `ReconstructZ(pack: true)`.
fn normal_to_float_rgba(rgba_f32: &[f32]) -> Vec<f32> {
    let pack = |v: f32| f32::midpoint(v, 1.0).powf(2.2);
    let mut out = Vec::with_capacity(rgba_f32.len());
    for px in rgba_f32.as_chunks::<4>().0 {
        let (x, y) = (px[0], px[1]);
        let z = (1.0 - (x * x + y * y)).max(0.0).sqrt();
        out.extend_from_slice(&[pack(y), pack(x), pack(z), 1.0]);
    }
    out
}

/// Encode an assembled DDS set as editable image(s):
/// `("", bytes)` plus `("_alpha", bytes)` when the gloss
/// companion is separated instead of merged into alpha.
/// BC5 normals keep the reference float packing (TIFF
/// float, PNG 16-bit; TGA is 8-bit, so normals exported as
/// TGA lose precision — TIFF/PNG are the round-trip forms).
/// Shared by the file converter and Browser Textures
/// Save-as, so a pak texture exports exactly like a loose
/// one.
pub fn encode_export(
    color: &Dds,
    alpha: Option<&Dds>,
    is_id: bool,
    format: ImageFormat,
    separate_gloss: bool,
) -> Result<Vec<(&'static str, Vec<u8>)>> {
    // some formats (R8, float, BC6H…) have no DecodeContent but still
    // decode through the 8-bit path; only normals need the distinction
    let is_normal = matches!(
        color.decode_content(),
        Ok(DecodeContent::Bc5UNorm | DecodeContent::Bc5SNorm)
    );
    // 8-bit decode keeps the stored (sRGB-encoded) bytes untouched, which is what we want
    let id0 = SubresourceId::new(0, 0, 0);
    let (w, h) = {
        let (w, h, _) = color.mip_dimensions(0)?;
        (w, h)
    };
    let alpha8 = match alpha {
        Some(a) => Some(alpha_plane(a, w, h)?),
        None => None,
    };
    let mut outputs: Vec<(&'static str, Vec<u8>)> = Vec::new();
    if let (Some(a8), true) = (&alpha8, separate_gloss) {
        let bytes = match format {
            ImageFormat::Tiff => encode_tiff(|e| Ok(e.write_image::<colortype::Gray8>(w, h, a8)?))?,
            ImageFormat::Png => encode_png::<image::Luma<u8>>(w, h, a8)?,
            ImageFormat::Tga => encode_tga(w, h, a8, image::ExtendedColorType::L8)?,
        };
        outputs.push(("_alpha", bytes));
    }
    let merge_alpha = if separate_gloss {
        None
    } else {
        alpha8.as_deref()
    };
    let bytes = if is_normal && !is_id {
        let f = color.decode_rgba_f32(id0)?;
        let mut px = normal_to_float_rgba(&f.pixels);
        if let Some(a) = merge_alpha {
            for (px, v) in px.as_chunks_mut::<4>().0.iter_mut().zip(a) {
                px[3] = f32::from(*v) / 255.0;
            }
        }
        match format {
            ImageFormat::Tiff => {
                encode_tiff(|e| Ok(e.write_image::<colortype::RGBA32Float>(w, h, &px)?))?
            }
            ImageFormat::Png => encode_png_rgba_f32(w, h, &px)?,
            ImageFormat::Tga => {
                let px8: Vec<u8> = px.iter().map(|v| float_to_u8(*v)).collect();
                encode_tga(w, h, &px8, image::ExtendedColorType::Rgba8)?
            }
        }
    } else {
        let mut img = crate::tex::codec::decode_dds_obj(color)?;
        if let Some(a) = merge_alpha {
            for (px, v) in img.pixels.as_chunks_mut::<4>().0.iter_mut().zip(a) {
                px[3] = *v;
            }
        }
        match format {
            ImageFormat::Tiff => {
                encode_tiff(|e| Ok(e.write_image::<colortype::RGBA8>(w, h, &img.pixels)?))?
            }
            ImageFormat::Png => encode_png::<image::Rgba<u8>>(w, h, &img.pixels)?,
            ImageFormat::Tga => encode_tga(w, h, &img.pixels, image::ExtendedColorType::Rgba8)?,
        }
    };
    outputs.push(("", bytes));
    Ok(outputs)
}

pub fn convert(input: &Path, opts: &Options) -> Result<Vec<PathBuf>> {
    let tex: KcdTexture = kcd::load(input)?;
    let name = stem(input);
    let is_id = name.to_ascii_lowercase().ends_with("_id");
    let dir = output_dir(opts, input);
    let single_file = match &opts.output {
        Output::File(f) => Some(f.as_path()),
        _ => None,
    };

    if single_file.is_some() && opts.separate_gloss && tex.alpha.is_some() {
        return Err(TexError::msg(
            "output must be a folder to separate the gloss map",
        ));
    }
    // Every output is encoded in memory first and written
    // only once all of them succeeded: a decode/encode
    // failure used to leave the raw DDS / gloss file behind
    // as a partial conversion.
    let mut outputs: Vec<(PathBuf, Vec<u8>)> = Vec::new();

    // raw DDS
    let mut raw_overwrote_base = false;
    if opts.save_raw_dds {
        let mut target =
            single_file.map_or_else(|| dir.join(format!("{name}.dds")), Path::to_path_buf);
        if single_file.is_some() {
            // raw DDS must not be overwritten by the TIFF written to the
            // same single output file
            target = target.with_extension("dds");
        }
        let mut bytes = Vec::with_capacity(148 + tex.color.data.len());
        tex.color.write(&mut bytes)?;
        raw_overwrote_base = same_path(&target, input);
        outputs.push((target, bytes));
    }

    let out_path = single_file.map_or_else(
        || dir.join(format!("{name}.{}", opts.format.extension())),
        Path::to_path_buf,
    );
    if same_path(&out_path, input) {
        return Err(TexError::msg(
            "output file is the input texture; refusing to overwrite it",
        ));
    }
    for (suffix, bytes) in encode_export(
        &tex.color,
        tex.alpha.as_ref(),
        is_id,
        opts.format,
        opts.separate_gloss,
    )? {
        let path = if suffix.is_empty() {
            out_path.clone()
        } else {
            dir.join(format!("{name}{suffix}.{}", opts.format.extension()))
        };
        outputs.push((path, bytes));
    }

    // All encodes succeeded: write (each atomic, so a crash
    // can never leave a half-written file).
    let mut written = Vec::with_capacity(outputs.len());
    for (path, bytes) in &outputs {
        write_atomic(path, bytes)?;
        written.push(path.clone());
    }

    // cleanup only after everything succeeded
    if opts.delete_sources {
        delete_unkept(
            &written,
            tex.color_mips
                .iter()
                .chain(tex.alpha_mips.iter())
                .map(PathBuf::as_path)
                .chain(tex.alpha_base.as_deref())
                .chain((!raw_overwrote_base).then_some(input)),
        );
    }
    Ok(written)
}

/// Delete `paths` unless they are among the written outputs.
fn delete_unkept<'a>(written: &[PathBuf], paths: impl Iterator<Item = &'a Path>) {
    for p in paths {
        if !written.iter().any(|w| same_path(w, p)) {
            // Cleanup of split parts after a successful merge;
            // a leftover part is overwritten on next export.
            // Cleanup only (see above).
            let _ = std::fs::remove_file(p);
        }
    }
}

fn has_ext(path: &Path, exts: &[&str]) -> bool {
    path.extension()
        .is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn collect_matching(dir: &Path, recursive: bool, keep: fn(&Path) -> bool) -> Result<Vec<PathBuf>> {
    fn walk(
        dir: &Path,
        recursive: bool,
        keep: fn(&Path) -> bool,
        out: &mut Vec<PathBuf>,
    ) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            // Never follow symlinked dirs (cycles); a
            // symlinked file is a real input, not skipped.
            if entry.file_type().is_ok_and(|t| t.is_symlink()) && path.is_dir() {
                continue;
            }
            if path.is_dir() {
                if recursive {
                    walk(&path, recursive, keep, out)?;
                }
            } else if keep(&path) {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, recursive, keep, &mut out)?;
    out.sort();
    Ok(out)
}

/// All `.dds` files of a folder (the split parts `.dds.1`, `.dds.a`, … do not end in `.dds` and are skipped).
pub fn collect_inputs(dir: &Path, recursive: bool) -> Result<Vec<PathBuf>> {
    collect_matching(dir, recursive, |p| has_ext(p, &["dds"]))
}

/// Run `convert_one` over `inputs` in parallel; the output folder
/// mirrors the sub-folder layout. Every file is attempted; the
/// result lists each file with its outcome.
fn batch_with(
    inputs: &[PathBuf],
    input_dir: &Path,
    output_dir: Option<&Path>,
    opts: &Options,
    recursive: bool,
    empty_msg: &str,
    convert_one: fn(&Path, &Options) -> Result<Vec<PathBuf>>,
) -> Result<Vec<(PathBuf, Result<Vec<PathBuf>>)>> {
    if inputs.is_empty() {
        return Err(TexError::msg(format!(
            "{empty_msg} in {}{}",
            input_dir.display(),
            if recursive { " or its subfolders" } else { "" }
        )));
    }
    // Each worker returns its own results: no Mutex around
    // a shared Vec for disjoint work. A panicked slot is an
    // internal error for that input, never a silently short
    // batch (the caller counts successes from this list).
    let order: Vec<usize> = (0..inputs.len()).collect();
    let done =
        crate::util::parallel_slots(&order, usize::MAX, crate::util::PanicPolicy::Skip, |i| {
            let file = &inputs[i];
            let mut o = opts.clone();
            o.output = match output_dir {
                Some(root) => {
                    let rel = file.parent().and_then(|p| p.strip_prefix(input_dir).ok());
                    Output::Dir(rel.map_or_else(|| root.to_path_buf(), |r| root.join(r)))
                }
                None => Output::BesideInput,
            };
            let r = convert_one(file, &o);
            (file.clone(), r)
        });
    let done: Vec<(PathBuf, Result<Vec<PathBuf>>)> = done
        .into_iter()
        .enumerate()
        .map(|(i, slot)| {
            slot.unwrap_or_else(|| {
                (
                    inputs[i].clone(),
                    Err(TexError::msg("internal error (panic)")),
                )
            })
        })
        .collect();
    Ok(done)
}

/// Converts every texture below `input_dir` (in parallel).
pub fn batch(
    input_dir: &Path,
    output_dir: Option<&Path>,
    opts: &Options,
    recursive: bool,
) -> Result<Vec<(PathBuf, Result<Vec<PathBuf>>)>> {
    batch_with(
        &collect_inputs(input_dir, recursive)?,
        input_dir,
        output_dir,
        opts,
        recursive,
        "No .dds files found",
        convert,
    )
}

// ── Importer: the exporter in reverse ────────────────────────────────────
//
// PNG/TGA/TIFF/JPEG -> KCD split DDS set (`x.dds` + `x.dds.1..N` + `x.dds.a`):
//  * format profile from the file name suffix (`_dif` BC7 sRGB, `_ddna`
//    BC5, `_id` RGBA8 bit-exact, …), full mip chain;
//  * normal maps: the exporter's packed float layout is unpacked back
//    to BC5 X/Y (Z is dropped; the game reconstructs it);
//  * alpha/gloss: a separate `<stem>_alpha.tif/png` (separate-gloss
//    mode) or a non-opaque alpha channel becomes the `.a` companion
//    (BC4, header without magic, split like the colour texture);
//  * `save_raw_dds` in reverse: write one combined, unsplit `.dds`
//    instead of the split set;
//  * stale split parts from a previous, larger texture are removed so
//    they cannot corrupt the new chain.

/// Remove split parts `.{start}{suffix}`..`.63{suffix}` left over
/// from a previous, larger texture (stops at the first gap).
fn remove_stale_parts(base: &Path, start: usize, suffix: &str) {
    for stale in start..=63 {
        let p = suffixed(base, &format!(".{stale}{suffix}"));
        if !p.exists() {
            break;
        }
        // Cleanup only (see above).
        let _ = std::fs::remove_file(p);
    }
}

struct DecodedImage {
    width: u32,
    height: u32,
    pixels: Pixels,
}

/// Decoded source pixels, kept unconverted until RGBA8 is
/// actually needed (float normals never need it). One enum
/// instead of the old `img`/`floats` option pair, whose
/// both/neither states were representable but meaningless.
enum Pixels {
    /// 8/16-bit source, as decoded.
    Dynamic(image::DynamicImage),
    /// Float source (exported normals), RGBA f32.
    FloatRgba(Vec<f32>),
}

/// `image` crate float -> u8 conversion (NaN maps to 255).
fn float_to_u8(v: f32) -> u8 {
    let clamped = if v < 1.0 { v.max(0.0) } else { 1.0 };
    (clamped * 255.0).round() as u8
}

impl Pixels {
    /// Convert to RGBA8 now (the lazy step).
    fn into_rgba8(self) -> Vec<u8> {
        match self {
            Pixels::Dynamic(image::DynamicImage::ImageRgba8(buf)) => buf.into_raw(),
            Pixels::Dynamic(img) => img.to_rgba8().into_raw(),
            Pixels::FloatRgba(floats) => floats.iter().map(|v| float_to_u8(*v)).collect(),
        }
    }
}

impl DecodedImage {
    fn into_rgba8(self) -> Vec<u8> {
        self.pixels.into_rgba8()
    }
}

/// Decode a TIFF/PNG (8/16-bit or float); RGBA8 conversion is lazy.
fn decode_image_file(path: &Path) -> Result<DecodedImage> {
    use image::GenericImageView as _;
    let bytes = std::fs::read(path)?;
    // TGA has no magic bytes to guess from; the extension decides.
    let img = if has_ext(path, &["tga"]) {
        image::load_from_memory_with_format(&bytes, image::ImageFormat::Tga)
    } else {
        image::load_from_memory(&bytes)
    }
    .map_err(|e| TexError::msg(format!("cannot read {}: {e}", path.display())))?;
    let (width, height) = img.dimensions();
    let pixels = match img {
        image::DynamicImage::ImageRgba32F(buf) => Pixels::FloatRgba(buf.into_raw()),
        image::DynamicImage::ImageRgb32F(buf) => Pixels::FloatRgba(
            buf.into_raw()
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 1.0])
                .collect(),
        ),
        img => Pixels::Dynamic(img),
    };
    Ok(DecodedImage {
        width,
        height,
        pixels,
    })
}

/// Inverse of the exporter's `normal_to_float_rgba` packing:
/// exported R/G/B = pack(y)/pack(x)/pack(z), pack(v) = ((v+1)/2)^2.2.
/// Returns RGBA8 with R=x, G=y in UNORM for BC5 encoding.
fn unpack_normal(w: u32, h: u32, rgba8: &[u8], floats: Option<&[f32]>) -> Vec<u8> {
    let unpack = |v: f32| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 2.0 - 1.0).clamp(-1.0, 1.0);
    let to_byte = |v: f32| ((v + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
    let mut out = Vec::with_capacity((u64::from(w) * u64::from(h) * 4) as usize);
    if let Some(f) = floats {
        for px in f.as_chunks::<4>().0 {
            let x = unpack(px[1]);
            let y = unpack(px[0]);
            out.extend_from_slice(&[to_byte(x), to_byte(y), 128, 255]);
        }
    } else {
        // 256-entry LUT: byte -> unpacked byte, bit-exact with
        // the float formula above.
        static LUT: std::sync::OnceLock<[u8; 256]> = std::sync::OnceLock::new();
        let lut = LUT.get_or_init(|| {
            let mut lut = [0u8; 256];
            for (i, slot) in lut.iter_mut().enumerate() {
                *slot = to_byte(unpack(i as f32 / 255.0));
            }
            lut
        });
        for px in rgba8.as_chunks::<4>().0 {
            out.extend_from_slice(&[lut[px[1] as usize], lut[px[0] as usize], 128, 255]);
        }
    }
    out
}

/// One image encoded as a KCD texture set, not yet written:
/// `(suffix, bytes)` parts (`""` main, `.1…N`, `.a`, `.1a…`)
/// plus the facts a confirm/report needs. Splitting encode
/// from write lets replace-in-place name every file before
/// anything on disk changes.
pub struct EncodedImport {
    pub files: Vec<(String, Vec<u8>)>,
    pub width: u32,
    pub height: u32,
    pub profile: crate::image::FormatProfile,
    /// Profile came from `Options::profile`, not suffix detection.
    pub profile_manual: bool,
    /// Encode target actually used (`BC7`, `RGBA8` for tiny…).
    pub target_label: &'static str,
    pub warnings: Vec<String>,
    /// `<stem>_alpha.*` consumed as the gloss companion.
    pub alpha_source: Option<PathBuf>,
}

impl std::fmt::Debug for EncodedImport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncodedImport")
            .field("files", &self.files.len())
            .field("width", &self.width)
            .field("height", &self.height)
            .field("profile", &self.profile)
            .finish_non_exhaustive()
    }
}

/// Encode one PNG/TGA/TIFF/JPEG image as a KCD texture set.
/// `profile_name` is the destination texture file name whose
/// suffix selects the profile when `opts.profile` is `None`
/// (replace-in-place: the existing texture's name, not the
/// picked image's). `save_raw_dds` = one combined `.dds`
/// (+ trimmed `.a`) instead of the split set; either way a
/// full mip chain is generated.
pub fn encode_import(input: &Path, opts: &Options, profile_name: &str) -> Result<EncodedImport> {
    use crate::image::FormatProfile;
    use crate::tex::codec::{encode_dds, encode_dds_srgb, Target};

    let name = stem(input);
    let profile = opts
        .profile
        .unwrap_or_else(|| FormatProfile::detect(profile_name));
    let decoded = decode_image_file(input)?;
    let (w, h) = (decoded.width, decoded.height);
    if w == 0 || h == 0 {
        return Err(TexError::msg("image has zero size"));
    }
    let mut warnings = Vec::new();
    if !w.is_power_of_two() || !h.is_power_of_two() {
        warnings.push(format!(
            "Dimensions {w}×{h} are not power-of-two; the game may reject this texture."
        ));
    }
    if w < 4 || h < 4 {
        warnings.push("Texture is smaller than 4×4; written uncompressed (RGBA8).".into());
    }
    if w > 8192 || h > 8192 {
        warnings.push(format!("Texture is very large ({w}×{h})."));
    }

    // alpha/gloss companion source
    let mut alpha_plane: Option<Vec<u8>> = None;
    let mut alpha_source: Option<PathBuf> = None;
    if opts.separate_gloss {
        for ext in ["tif", "tiff", "png", "tga"] {
            let candidate = input.with_file_name(format!("{name}_alpha.{ext}"));
            if candidate.is_file() {
                let alpha_img = decode_image_file(&candidate)?;
                let (aw, ah) = (alpha_img.width, alpha_img.height);
                let apx = alpha_img.into_rgba8();
                if (aw, ah) != (w, h) {
                    return Err(TexError::msg(format!(
                        "alpha map is {aw}x{ah}, colour is {w}x{h}"
                    )));
                }
                alpha_plane = Some(apx.as_chunks::<4>().0.iter().map(|p| p[0]).collect());
                alpha_source = Some(candidate);
                break;
            }
        }
    }
    let is_id = profile == FormatProfile::Id;
    // Merged gloss in the alpha channel splits back out.
    // Float normals read alpha (and unpack) from the floats
    // directly — RGBA8 is never materialized for them; every
    // other shape materializes once and derives both the
    // alpha plane and the encode pixels from it.
    let pixels = match decoded.pixels {
        Pixels::FloatRgba(floats) if profile == FormatProfile::Normal => {
            if alpha_plane.is_none()
                && !is_id
                && floats
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| float_to_u8(p[3]) != 255)
            {
                alpha_plane = Some(
                    floats
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|p| float_to_u8(p[3]))
                        .collect(),
                );
            }
            unpack_normal(w, h, &[], Some(&floats))
        }
        pixels => {
            let mut px = pixels.into_rgba8();
            if alpha_plane.is_none() && !is_id && px.as_chunks::<4>().0.iter().any(|p| p[3] != 255)
            {
                alpha_plane = Some(px.as_chunks::<4>().0.iter().map(|p| p[3]).collect());
            }
            if profile == FormatProfile::Normal {
                unpack_normal(w, h, &px, None)
            } else {
                if alpha_plane.is_some() {
                    for p in px.as_chunks_mut::<4>().0 {
                        p[3] = 255;
                    }
                }
                px
            }
        }
    };

    let target = if w < 4 || h < 4 {
        Target::Rgba8
    } else {
        profile.target()
    };
    let encoded = if profile.is_srgb() {
        encode_dds_srgb(&pixels, w, h, target, true)?
    } else {
        encode_dds(&pixels, w, h, target, true)?
    };
    // Encode the alpha companion before producing any part:
    // its failure must not leave a partial set anywhere.
    let alpha_dds = alpha_plane
        .map(|plane| {
            let rgba: Vec<u8> = plane.iter().flat_map(|v| [*v, *v, *v, 255]).collect();
            let alpha_target = if w < 4 || h < 4 {
                Target::Rgba8
            } else {
                Target::Bc4
            };
            encode_dds(&rgba, w, h, alpha_target, true)
        })
        .transpose()?;

    let mut files = if opts.save_raw_dds {
        vec![(String::new(), encoded)]
    } else {
        crate::tex::set::split_parts(&encoded, false)?
    };
    if let Some(alpha_dds) = alpha_dds {
        if opts.save_raw_dds {
            files.push((
                ".a".to_owned(),
                alpha_dds[4.min(alpha_dds.len())..].to_vec(),
            ));
        } else {
            files.extend(crate::tex::set::split_parts(&alpha_dds, true)?);
        }
    }
    Ok(EncodedImport {
        files,
        width: w,
        height: h,
        profile,
        profile_manual: opts.profile.is_some(),
        target_label: FormatProfile::target_label(target),
        warnings,
        alpha_source,
    })
}

/// Import one image as a KCD texture. Options mirror the exporter:
/// `separate_gloss` reads `<stem>_alpha.*` as the companion,
/// `save_raw_dds` writes one combined `.dds` instead of the split set,
/// `delete_sources` removes the input image(s) after success.
/// Stale split parts from a previous, larger texture are removed
/// so they cannot corrupt the new chain.
pub fn import(input: &Path, opts: &Options) -> Result<Vec<PathBuf>> {
    let name = stem(input);
    let dir = output_dir(opts, input);
    let base = match &opts.output {
        Output::File(f) => f.clone(),
        _ => dir.join(format!("{name}.dds")),
    };
    if same_path(&base, input) {
        return Err(TexError::msg(
            "output file is the input image; refusing to overwrite it",
        ));
    }
    // Profile by the destination name when an output file was
    // named explicitly, else the input stem (same stem).
    let profile_name = base
        .file_name()
        .map_or_else(|| name.clone(), |n| n.to_string_lossy().into_owned());
    let encoded = encode_import(input, opts, &profile_name)?;
    std::fs::create_dir_all(&dir)?;
    let mut written = Vec::with_capacity(encoded.files.len());
    let mut colour_parts = 0usize;
    let mut alpha_parts = 0usize;
    for (suffix, bytes) in &encoded.files {
        if suffix.ends_with('a') {
            alpha_parts += 1;
        } else {
            colour_parts += 1;
        }
        let path = suffixed(&base, suffix);
        write_atomic(&path, bytes)?;
        written.push(path);
    }
    // Stale parts past the new chain (or a whole stale alpha
    // companion) would shadow the new texture in the game.
    remove_stale_parts(&base, colour_parts.max(1), "");
    if alpha_parts > 0 {
        remove_stale_parts(&base, alpha_parts, "a");
    } else {
        let stale = suffixed(&base, ".a");
        if stale.exists() {
            // Stale split part cleanup; failure only leaves a
            // file the next import overwrites/removes again.
            let _ = std::fs::remove_file(&stale);
            remove_stale_parts(&base, 1, "a");
        }
    }
    if opts.delete_sources {
        delete_unkept(
            &written,
            std::iter::once(input).chain(encoded.alpha_source.as_deref()),
        );
    }
    Ok(written)
}

/// All importable images of a folder (`.tif`/`.tiff`/`.png`/
/// `.tga`/`.jpg`/`.jpeg`, minus `<stem>_alpha.*` companions,
/// which are consumed by their colour map).
pub fn collect_import_inputs(dir: &Path, recursive: bool) -> Result<Vec<PathBuf>> {
    collect_matching(dir, recursive, |p| {
        has_ext(p, &["tif", "tiff", "png", "tga", "jpg", "jpeg"])
            && !stem(p).to_ascii_lowercase().ends_with("_alpha")
    })
}

/// Import every image below `input_dir` (in parallel), mirroring the
/// exporter's batch: output folder mirrors the sub-folder layout.
pub fn import_batch(
    input_dir: &Path,
    output_dir: Option<&Path>,
    opts: &Options,
    recursive: bool,
) -> Result<Vec<(PathBuf, Result<Vec<PathBuf>>)>> {
    batch_with(
        &collect_import_inputs(input_dir, recursive)?,
        input_dir,
        output_dir,
        opts,
        recursive,
        "No .tif/.png/.tga/.jpg files found",
        import,
    )
}

#[cfg(test)]
mod tests;
