//! KCD texture -> TIFF (+ optional raw DDS / separate gloss map).
//!
//! Behaviour follows `KCDTextureExporter` so existing modding workflows keep working:
//!  * BC5 normal maps: Z is reconstructed and the result is written as a 32-bit float TIFF
//!    (channel order / 2.2 packing identical to the reference tool).
//!  * `*_id` textures: stay bit-exact (no float round trip).
//!  * Everything else: 8-bit RGBA TIFF.
//!  * Alpha companion (`.a`): merged into the alpha channel, or written to `<stem>_alpha.tif`.
use crate::tex::kcd::{self, KcdTexture};
use crate::tex::{Result, TexError};
use rusty_dds::{Dds, DecodeContent, SubresourceId};
use std::io::{Cursor, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use tiff::encoder::{colortype, TiffEncoder};

/// Where converted output goes. (Was two `Option<PathBuf>`s whose
/// both-`Some` combination had comment-only precedence.)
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
}

impl ImageFormat {
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            ImageFormat::Tiff => "tif",
            ImageFormat::Png => "png",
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
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map_or_else(|| "texture".into(), |s| s.to_string_lossy().into_owned())
}

fn is_srgb(dds: &Dds) -> bool {
    dds.get_dxgi_format()
        .is_some_and(|f| format!("{f:?}").to_ascii_lowercase().contains("srgb"))
}

#[derive(Clone, Default)]
struct SharedBuf(std::rc::Rc<std::cell::RefCell<Cursor<Vec<u8>>>>);
impl Write for SharedBuf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Seek for SharedBuf {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.0.borrow_mut().seek(pos)
    }
}

fn write_all<F: FnOnce(&mut TiffEncoder<SharedBuf>) -> Result<()>>(
    path: &Path,
    f: F,
) -> Result<()> {
    // encode in memory, then atomic write: a disk-full error is reported
    // instead of leaving a truncated TIFF (BufWriter drop swallows it)
    let buf = SharedBuf::default();
    let mut enc = TiffEncoder::new(buf.clone())?;
    f(&mut enc)?;
    drop(enc);
    let bytes = buf.0.borrow().get_ref().clone();
    crate::util::write_atomic(path, &bytes).map_err(|e| TexError::msg(e.to_string()))?;
    Ok(())
}

fn write_png_rgba8(path: &Path, w: u32, h: u32, pixels: &[u8]) -> Result<()> {
    let img = image::RgbaImage::from_raw(w, h, pixels.to_vec())
        .ok_or_else(|| TexError::msg("decoded DDS has inconsistent size"))?;
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png)
        .map_err(|e| TexError::msg(e.to_string()))?;
    crate::util::write_atomic(path, buf.get_ref()).map_err(|e| TexError::msg(e.to_string()))
}

/// Float normal data as 16-bit PNG (PNG has no float; 16-bit keeps the
/// packed values precise enough to import back).
fn write_png_rgba_f32(path: &Path, w: u32, h: u32, pixels: &[f32]) -> Result<()> {
    let px16: Vec<u16> = pixels
        .iter()
        .map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16)
        .collect();
    let img = image::ImageBuffer::<image::Rgba<u16>, _>::from_raw(w, h, px16)
        .ok_or_else(|| TexError::msg("decoded DDS has inconsistent size"))?;
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png)
        .map_err(|e| TexError::msg(e.to_string()))?;
    crate::util::write_atomic(path, buf.get_ref()).map_err(|e| TexError::msg(e.to_string()))
}

fn write_png_gray8(path: &Path, w: u32, h: u32, pixels: &[u8]) -> Result<()> {
    let img = image::GrayImage::from_raw(w, h, pixels.to_vec())
        .ok_or_else(|| TexError::msg("decoded DDS has inconsistent size"))?;
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png)
        .map_err(|e| TexError::msg(e.to_string()))?;
    crate::util::write_atomic(path, buf.get_ref()).map_err(|e| TexError::msg(e.to_string()))
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Red channel of an alpha/gloss texture as 8-bit, resampled (nearest) to `w`x`h` if needed.
fn alpha_plane(a: &Dds, w: u32, h: u32) -> Result<Vec<u8>> {
    let img = crate::tex::codec::decode_dds_obj(a)?;
    if img.width == w && img.height == h {
        return Ok(img.pixels.chunks_exact(4).map(|p| p[0]).collect());
    }
    let mut out = Vec::with_capacity((w as u64 * h as u64) as usize);
    for y in 0..h {
        let sy = (y as u64 * img.height as u64 / h as u64) as usize;
        for x in 0..w {
            let sx = (x as u64 * img.width as u64 / w as u64) as usize;
            out.push(img.pixels[(sy * img.width as usize + sx) * 4]);
        }
    }
    Ok(out)
}

/// Port of the reference `ReconstructZ(pack: true)`.
fn normal_to_float_rgba(rgba_f32: &[f32]) -> Vec<f32> {
    let pack = |v: f32| ((v + 1.0) / 2.0).powf(2.2);
    let mut out = Vec::with_capacity(rgba_f32.len());
    for px in rgba_f32.chunks_exact(4) {
        let (x, y) = (px[0], px[1]);
        let z = (1.0 - (x * x + y * y)).max(0.0).sqrt();
        out.extend_from_slice(&[pack(y), pack(x), pack(z), 1.0]);
    }
    out
}

pub fn convert(input: &Path, opts: &Options) -> Result<Vec<PathBuf>> {
    let tex: KcdTexture = kcd::load(input)?;
    let name = stem(input);
    let is_id = name.to_ascii_lowercase().ends_with("_id");
    let dir = match &opts.output {
        Output::Dir(d) => d.clone(),
        _ => input
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
    };
    let single_file = match &opts.output {
        Output::File(f) => Some(f.as_path()),
        _ => None,
    };

    if single_file.is_some() && opts.separate_gloss && tex.alpha.is_some() {
        return Err(TexError::msg(
            "output must be a folder to separate the gloss map",
        ));
    }
    let mut written = Vec::new();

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
        if let Some(p) = target.parent() {
            if !p.as_os_str().is_empty() {
                std::fs::create_dir_all(p)?;
            }
        }
        let mut bytes = Vec::new();
        tex.color.write(&mut bytes)?;
        // write via temp file so a crash can never leave a half-written base texture
        let tmp = target.with_extension("dds.tmp");
        std::fs::write(&tmp, &bytes)?;
        std::fs::rename(&tmp, &target)?;
        raw_overwrote_base = same_path(&target, input);
        written.push(target);
    }

    // decode colour
    // some formats (R8, float, BC6H…) have no DecodeContent but still
    // decode through the 8-bit path; only normals need the distinction
    let is_normal = matches!(
        tex.color.decode_content(),
        Ok(DecodeContent::Bc5UNorm | DecodeContent::Bc5SNorm)
    );
    let srgb = is_srgb(&tex.color);
    let _ = srgb; // 8-bit decode keeps the stored (sRGB-encoded) bytes untouched, which is what we want
    let id0 = SubresourceId::new(0, 0, 0);
    let (w, h) = {
        let (w, h, _) = tex.color.mip_dimensions(0)?;
        (w, h)
    };

    let alpha8 = match &tex.alpha {
        Some(a) => Some(alpha_plane(a, w, h)?),
        None => None,
    };

    // separate gloss
    if let (Some(a8), true) = (&alpha8, opts.separate_gloss) {
        let p = dir.join(format!("{name}_alpha.{}", opts.format.extension()));
        match opts.format {
            ImageFormat::Tiff => {
                write_all(&p, |e| Ok(e.write_image::<colortype::Gray8>(w, h, a8)?))?;
            }
            ImageFormat::Png => write_png_gray8(&p, w, h, a8)?,
        }
        written.push(p);
    }
    let merge_alpha = if opts.separate_gloss {
        None
    } else {
        alpha8.as_deref()
    };

    let out_path = single_file.map_or_else(
        || dir.join(format!("{name}.{}", opts.format.extension())),
        Path::to_path_buf,
    );
    if same_path(&out_path, input) {
        return Err(TexError::msg(
            "output file is the input texture; refusing to overwrite it",
        ));
    }
    if is_normal && !is_id {
        let f = tex.color.decode_rgba_f32(id0)?;
        let mut px = normal_to_float_rgba(&f.pixels);
        if let Some(a) = merge_alpha {
            for (i, v) in a.iter().enumerate() {
                px[i * 4 + 3] = *v as f32 / 255.0;
            }
        }
        match opts.format {
            ImageFormat::Tiff => write_all(&out_path, |e| {
                Ok(e.write_image::<colortype::RGBA32Float>(w, h, &px)?)
            })?,
            ImageFormat::Png => write_png_rgba_f32(&out_path, w, h, &px)?,
        }
    } else {
        let mut img = crate::tex::codec::decode_dds_obj(&tex.color)?;
        if let Some(a) = merge_alpha {
            for (i, v) in a.iter().enumerate() {
                img.pixels[i * 4 + 3] = *v;
            }
        }
        match opts.format {
            ImageFormat::Tiff => write_all(&out_path, |e| {
                Ok(e.write_image::<colortype::RGBA8>(w, h, &img.pixels)?)
            })?,
            ImageFormat::Png => write_png_rgba8(&out_path, w, h, &img.pixels)?,
        }
    }
    written.push(out_path);

    // cleanup only after everything succeeded
    if opts.delete_sources {
        let keep = |p: &Path| written.iter().any(|w| same_path(w, p));
        for p in tex.color_mips.iter().chain(tex.alpha_mips.iter()) {
            if !keep(p) {
                let _ = std::fs::remove_file(p);
            }
        }
        if let Some(a) = &tex.alpha_base {
            if !keep(a) {
                let _ = std::fs::remove_file(a);
            }
        }
        if !raw_overwrote_base && !keep(input) {
            let _ = std::fs::remove_file(input);
        }
    }
    Ok(written)
}

/// All `.dds` files of a folder (the split parts `.dds.1`, `.dds.a`, … do not end in `.dds` and are skipped).
pub fn collect_inputs(dir: &Path, recursive: bool) -> Result<Vec<PathBuf>> {
    fn walk(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            // never follow symlinked dirs: cycles and outside files
            if entry.file_type().is_ok_and(|t| t.is_symlink()) {
                continue;
            }
            if path.is_dir() {
                if recursive {
                    walk(&path, recursive, out)?;
                }
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("dds"))
            {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, recursive, &mut out)?;
    out.sort();
    Ok(out)
}

/// Converts every texture below `input_dir` (in parallel). The output folder mirrors the sub-folder layout.
/// Every file is attempted; the result lists each file with its outcome.
pub fn batch(
    input_dir: &Path,
    output_dir: Option<&Path>,
    opts: &Options,
    recursive: bool,
) -> Result<Vec<(PathBuf, Result<Vec<PathBuf>>)>> {
    let inputs = collect_inputs(input_dir, recursive)?;
    if inputs.is_empty() {
        return Err(TexError::msg(format!(
            "No .dds files found in {}{}",
            input_dir.display(),
            if recursive { " or its subfolders" } else { "" }
        )));
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::with_capacity(inputs.len()));
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(inputs.len());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(file) = inputs.get(i) else { break };
                let mut o = opts.clone();
                o.output = match output_dir {
                    Some(root) => {
                        let rel = file.parent().and_then(|p| p.strip_prefix(input_dir).ok());
                        Output::Dir(rel.map_or_else(|| root.to_path_buf(), |r| root.join(r)))
                    }
                    None => Output::BesideInput,
                };
                let r =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| convert(file, &o)))
                        .unwrap_or_else(|_| Err(TexError::msg("internal error (panic)")));
                results
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((file.clone(), r));
            });
        }
    });
    let mut v = results.into_inner().unwrap_or_else(|e| e.into_inner());
    v.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(v)
}

// ── Importer: the exporter in reverse ────────────────────────────────────
//
// TIFF/PNG -> KCD split DDS set (`x.dds` + `x.dds.1..N` + `x.dds.a`):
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

fn suffixed(base: &Path, suffix: &str) -> PathBuf {
    let mut s = base.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Write a complete DDS as a KCD split set at `base` (`x.dds`): header +
/// smallest mips (max dimension ≤ 64) in the main file, larger mips in
/// `.1`, `.2`, … (`.1` = next larger than main). With `alpha`, files get
/// the `a` suffix and the main header loses its magic, as in the game.
fn write_split_dds(bytes: &[u8], base: &Path, alpha: bool) -> Result<Vec<PathBuf>> {
    let dds = Dds::read_limited(bytes, crate::tex::codec::MAX_DDS_BYTES)?;
    let hl = if bytes.len() >= 88 && &bytes[84..88] == b"DX10" {
        148
    } else {
        128
    };
    let mips = dds.header.mip_map_count.unwrap_or(1).max(1) as usize;
    let mut sizes = Vec::with_capacity(mips);
    for m in 0..mips {
        sizes.push(dds.surface(SubresourceId::new(m as u32, 0, 0))?.data.len());
    }
    let data = &bytes[hl..];
    if sizes.iter().sum::<usize>() != data.len() {
        return Err(TexError::msg("encoded DDS payload size mismatch"));
    }
    // first mip that goes into the main file
    let mut first_small = mips - 1;
    for m in 0..mips {
        let (w, h, _) = dds.mip_dimensions(m as u32)?;
        if w.max(h) <= 64 {
            first_small = m;
            break;
        }
    }
    let suffix = if alpha { "a" } else { "" };
    let main_path = suffixed(base, if alpha { ".a" } else { "" });
    if let Some(parent) = main_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut written = Vec::new();
    let offset_of = |m: usize| sizes[..m].iter().sum::<usize>();
    let mut main = bytes[..hl].to_vec();
    main.extend_from_slice(&data[offset_of(first_small)..]);
    if alpha {
        main.drain(..4); // companion header has no DDS magic
    }
    crate::util::write_atomic(&main_path, &main).map_err(|e| TexError::msg(e.to_string()))?;
    written.push(main_path);
    let mut part = 0usize;
    for m in (0..first_small).rev() {
        part += 1;
        let p = suffixed(base, &format!(".{part}{suffix}"));
        crate::util::write_atomic(&p, &data[offset_of(m)..offset_of(m + 1)])
            .map_err(|e| TexError::msg(e.to_string()))?;
        written.push(p);
    }
    // remove stale parts from a previous larger texture
    for stale in (part + 1)..=63 {
        let p = suffixed(base, &format!(".{stale}{suffix}"));
        if !p.exists() {
            break;
        }
        let _ = std::fs::remove_file(p);
    }
    Ok(written)
}

struct DecodedImage {
    width: u32,
    height: u32,
    rgba8: Vec<u8>,
    /// Present when the source was a float image (exported normals).
    floats: Option<Vec<f32>>,
}

/// Decode a TIFF/PNG (8/16-bit or float) to RGBA8 + float pixels if any.
fn decode_image_file(path: &Path) -> Result<DecodedImage> {
    let bytes = std::fs::read(path)?;
    let img = image::load_from_memory(&bytes)
        .map_err(|e| TexError::msg(format!("cannot read {}: {e}", path.display())))?;
    let floats = match &img {
        image::DynamicImage::ImageRgba32F(buf) => Some(buf.as_raw().clone()),
        image::DynamicImage::ImageRgb32F(buf) => Some(
            buf.as_raw()
                .chunks_exact(3)
                .flat_map(|p| [p[0], p[1], p[2], 1.0])
                .collect(),
        ),
        _ => None,
    };
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(DecodedImage {
        width,
        height,
        rgba8: rgba.into_raw(),
        floats,
    })
}

/// Inverse of the exporter's `normal_to_float_rgba` packing:
/// exported R/G/B = pack(y)/pack(x)/pack(z), pack(v) = ((v+1)/2)^2.2.
/// Returns RGBA8 with R=x, G=y in UNORM for BC5 encoding.
fn unpack_normal(w: u32, h: u32, rgba8: &[u8], floats: Option<&[f32]>) -> Vec<u8> {
    let unpack = |v: f32| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 2.0 - 1.0).clamp(-1.0, 1.0);
    let to_byte = |v: f32| ((v + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
    let mut out = Vec::with_capacity((w as u64 * h as u64 * 4) as usize);
    match floats {
        Some(f) => {
            for px in f.chunks_exact(4) {
                let x = unpack(px[1]);
                let y = unpack(px[0]);
                out.extend_from_slice(&[to_byte(x), to_byte(y), 128, 255]);
            }
        }
        None => {
            for px in rgba8.chunks_exact(4) {
                let x = unpack(px[1] as f32 / 255.0);
                let y = unpack(px[0] as f32 / 255.0);
                out.extend_from_slice(&[to_byte(x), to_byte(y), 128, 255]);
            }
        }
    }
    out
}

/// Import one TIFF/PNG as a KCD texture. Options mirror the exporter:
/// `separate_gloss` reads `<stem>_alpha.*` as the companion,
/// `save_raw_dds` writes one combined `.dds` instead of the split set,
/// `delete_sources` removes the input image(s) after success.
pub fn import(input: &Path, opts: &Options) -> Result<Vec<PathBuf>> {
    use crate::image::FormatProfile;
    use crate::tex::codec::{encode_dds, encode_dds_srgb, Target};

    let name = stem(input);
    let profile = FormatProfile::detect(&format!("{name}.png"));
    let decoded = decode_image_file(input)?;
    let (w, h) = (decoded.width, decoded.height);
    let mut pixels = decoded.rgba8;
    let floats = decoded.floats;
    if w == 0 || h == 0 {
        return Err(TexError::msg("image has zero size"));
    }

    // alpha/gloss companion source
    let mut alpha_plane: Option<Vec<u8>> = None;
    let mut alpha_source: Option<PathBuf> = None;
    if opts.separate_gloss {
        for ext in ["tif", "tiff", "png"] {
            let candidate = input.with_file_name(format!("{name}_alpha.{ext}"));
            if candidate.is_file() {
                let alpha_img = decode_image_file(&candidate)?;
                let (aw, ah, apx) = (alpha_img.width, alpha_img.height, alpha_img.rgba8);
                if (aw, ah) != (w, h) {
                    return Err(TexError::msg(format!(
                        "alpha map is {aw}x{ah}, colour is {w}x{h}"
                    )));
                }
                alpha_plane = Some(apx.chunks_exact(4).map(|p| p[0]).collect());
                alpha_source = Some(candidate);
                break;
            }
        }
    }
    let is_id = profile == FormatProfile::Id;
    if alpha_plane.is_none() && !is_id && pixels.chunks_exact(4).any(|p| p[3] != 255) {
        // merged gloss in the alpha channel splits back out
        alpha_plane = Some(pixels.chunks_exact(4).map(|p| p[3]).collect());
    }

    if profile == FormatProfile::Normal {
        pixels = unpack_normal(w, h, &pixels, floats.as_deref());
    } else if alpha_plane.is_some() {
        for px in pixels.chunks_exact_mut(4) {
            px[3] = 255;
        }
    }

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

    let dir = match &opts.output {
        Output::Dir(d) => d.clone(),
        Output::File(f) => f
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
        Output::BesideInput => input
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
    };
    let base = match &opts.output {
        Output::File(f) => f.clone(),
        _ => dir.join(format!("{name}.dds")),
    };
    if same_path(&base, input) {
        return Err(TexError::msg(
            "output file is the input image; refusing to overwrite it",
        ));
    }
    std::fs::create_dir_all(&dir)?;

    let mut written = Vec::new();
    if opts.save_raw_dds {
        // one combined, unsplit .dds
        crate::util::write_atomic(&base, &encoded).map_err(|e| TexError::msg(e.to_string()))?;
        written.push(base.clone());
        // stale split parts would shadow the combined file in the game
        for stale in 1..=63 {
            let p = suffixed(&base, &format!(".{stale}"));
            if !p.exists() {
                break;
            }
            let _ = std::fs::remove_file(p);
        }
    } else {
        written.extend(write_split_dds(&encoded, &base, false)?);
    }

    if let Some(plane) = alpha_plane {
        let mut rgba = Vec::with_capacity(plane.len() * 4);
        for v in &plane {
            rgba.extend_from_slice(&[*v, *v, *v, 255]);
        }
        let alpha_target = if w < 4 || h < 4 {
            Target::Rgba8
        } else {
            Target::Bc4
        };
        let alpha_dds = encode_dds(&rgba, w, h, alpha_target, true)?;
        if opts.save_raw_dds {
            let p = suffixed(&base, ".a");
            crate::util::write_atomic(&p, &alpha_dds[4.min(alpha_dds.len())..])
                .map_err(|e| TexError::msg(e.to_string()))?;
            written.push(p);
        } else {
            written.extend(write_split_dds(&alpha_dds, &base, true)?);
        }
    } else {
        // no companion anymore: remove a stale one
        let stale = suffixed(&base, ".a");
        if stale.exists() {
            let _ = std::fs::remove_file(&stale);
            for i in 1..=63 {
                let p = suffixed(&base, &format!(".{i}a"));
                if !p.exists() {
                    break;
                }
                let _ = std::fs::remove_file(p);
            }
        }
    }

    if opts.delete_sources {
        let keep = |p: &Path| written.iter().any(|w| same_path(w, p));
        if !keep(input) {
            let _ = std::fs::remove_file(input);
        }
        if let Some(a) = &alpha_source {
            if !keep(a) {
                let _ = std::fs::remove_file(a);
            }
        }
    }
    Ok(written)
}

/// All importable images of a folder (`.tif`/`.tiff`/`.png`, minus
/// `<stem>_alpha.*` companions, which are consumed by their colour map).
pub fn collect_import_inputs(dir: &Path, recursive: bool) -> Result<Vec<PathBuf>> {
    fn walk(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_symlink()) {
                continue;
            }
            if path.is_dir() {
                if recursive {
                    walk(&path, recursive, out)?;
                }
            } else if path.extension().is_some_and(|e| {
                e.eq_ignore_ascii_case("tif")
                    || e.eq_ignore_ascii_case("tiff")
                    || e.eq_ignore_ascii_case("png")
            }) && !stem(&path).to_ascii_lowercase().ends_with("_alpha")
            {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, recursive, &mut out)?;
    out.sort();
    Ok(out)
}

/// Import every image below `input_dir` (in parallel), mirroring the
/// exporter's batch: output folder mirrors the sub-folder layout.
pub fn import_batch(
    input_dir: &Path,
    output_dir: Option<&Path>,
    opts: &Options,
    recursive: bool,
) -> Result<Vec<(PathBuf, Result<Vec<PathBuf>>)>> {
    let inputs = collect_import_inputs(input_dir, recursive)?;
    if inputs.is_empty() {
        return Err(TexError::msg(format!(
            "No .tif/.png files found in {}{}",
            input_dir.display(),
            if recursive { " or its subfolders" } else { "" }
        )));
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::with_capacity(inputs.len()));
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(inputs.len());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(file) = inputs.get(i) else { break };
                let mut o = opts.clone();
                o.output = match output_dir {
                    Some(root) => {
                        let rel = file.parent().and_then(|p| p.strip_prefix(input_dir).ok());
                        Output::Dir(rel.map_or_else(|| root.to_path_buf(), |r| root.join(r)))
                    }
                    None => Output::BesideInput,
                };
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| import(file, &o)))
                    .unwrap_or_else(|_| Err(TexError::msg("internal error (panic)")));
                results
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((file.clone(), r));
            });
        }
    });
    let mut v = results.into_inner().unwrap_or_else(|e| e.into_inner());
    v.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(v)
}
