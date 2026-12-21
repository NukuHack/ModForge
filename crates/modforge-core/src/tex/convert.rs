//! KCD texture -> TIFF (+ optional raw DDS / separate gloss map).
//!
//! Behaviour follows `KCDTextureExporter` so existing modding workflows keep working:
//!  * BC5 normal maps: Z is reconstructed and the result is written as a 32-bit float TIFF
//!    (channel order / 2.2 packing identical to the reference tool).
//!  * `*_id` textures: stay bit-exact (no float round trip).
//!  * Everything else: 8-bit RGBA TIFF.
//!  * Alpha companion (`.a`): merged into the alpha channel, or written to `<stem>_alpha.tif`.
use crate::tex::kcd::{self, header_len, suffixed, KcdTexture};
use crate::tex::{Result, TexError};
use rusty_dds::{Dds, DecodeContent, SubresourceId};
use std::io::Cursor;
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

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    crate::util::write_atomic(path, bytes).map_err(|e| TexError::msg(e.to_string()))
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map_or_else(|| "texture".into(), |s| s.to_string_lossy().into_owned())
}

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

    // decode colour
    // some formats (R8, float, BC6H…) have no DecodeContent but still
    // decode through the 8-bit path; only normals need the distinction
    let is_normal = matches!(
        tex.color.decode_content(),
        Ok(DecodeContent::Bc5UNorm | DecodeContent::Bc5SNorm)
    );
    // 8-bit decode keeps the stored (sRGB-encoded) bytes untouched, which is what we want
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
        let bytes = match opts.format {
            ImageFormat::Tiff => encode_tiff(|e| Ok(e.write_image::<colortype::Gray8>(w, h, a8)?))?,
            ImageFormat::Png => encode_png::<image::Luma<u8>>(w, h, a8)?,
        };
        outputs.push((p, bytes));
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
            for (px, v) in px.as_chunks_mut::<4>().0.iter_mut().zip(a) {
                px[3] = f32::from(*v) / 255.0;
            }
        }
        let bytes = match opts.format {
            ImageFormat::Tiff => {
                encode_tiff(|e| Ok(e.write_image::<colortype::RGBA32Float>(w, h, &px)?))?
            }
            ImageFormat::Png => encode_png_rgba_f32(w, h, &px)?,
        };
        outputs.push((out_path, bytes));
    } else {
        let mut img = crate::tex::codec::decode_dds_obj(&tex.color)?;
        if let Some(a) = merge_alpha {
            for (px, v) in img.pixels.as_chunks_mut::<4>().0.iter_mut().zip(a) {
                px[3] = *v;
            }
        }
        let bytes = match opts.format {
            ImageFormat::Tiff => {
                encode_tiff(|e| Ok(e.write_image::<colortype::RGBA8>(w, h, &img.pixels)?))?
            }
            ImageFormat::Png => encode_png::<image::Rgba<u8>>(w, h, &img.pixels)?,
        };
        outputs.push((out_path, bytes));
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
    let next = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(inputs.len());
    // Each worker returns its own results through the join handle:
    // no Mutex around a shared Vec for disjoint work.
    let mut done: Vec<(usize, PathBuf, Result<Vec<PathBuf>>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(file) = inputs.get(i) else { break };
                        let mut o = opts.clone();
                        o.output = match output_dir {
                            Some(root) => {
                                let rel =
                                    file.parent().and_then(|p| p.strip_prefix(input_dir).ok());
                                Output::Dir(
                                    rel.map_or_else(|| root.to_path_buf(), |r| root.join(r)),
                                )
                            }
                            None => Output::BesideInput,
                        };
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            convert_one(file, &o)
                        }))
                        .unwrap_or_else(|_| Err(TexError::msg("internal error (panic)")));
                        mine.push((i, file.clone(), r));
                    }
                    mine
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    // A worker panicking outside the per-file catch_unwind
    // drops its unfinished inputs; report each missing input
    // as an internal error instead of a silently short batch
    // (the caller counts successes from this list).
    if done.len() < inputs.len() {
        let mut seen = vec![false; inputs.len()];
        for (i, _, _) in &done {
            seen[*i] = true;
        }
        for (i, file) in inputs.iter().enumerate() {
            if !seen[i] {
                done.push((
                    i,
                    file.clone(),
                    Err(TexError::msg("internal error (worker panicked)")),
                ));
            }
        }
    }
    // Input order (collect_inputs sorts), by slot index:
    // sorting by path again was O(n log n) path compares to
    // reproduce the order the inputs already had.
    done.sort_by_key(|(i, _, _)| *i);
    Ok(done.into_iter().map(|(_, file, r)| (file, r)).collect())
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

/// Write a complete DDS as a KCD split set at `base` (`x.dds`): header +
/// smallest mips (max dimension ≤ 64) in the main file, larger mips in
/// `.1`, `.2`, … (`.1` = next larger than main). With `alpha`, files get
/// the `a` suffix and the main header loses its magic, as in the game.
fn write_split_dds(bytes: &[u8], base: &Path, alpha: bool) -> Result<Vec<PathBuf>> {
    let dds = rusty_dds::DdsView::parse(bytes)?; // zero-copy: only sizes/dims needed
    let hl = header_len(bytes)?;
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
    if let Some(parent) = main_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut written = Vec::new();
    let offset_of = |m: usize| sizes[..m].iter().sum::<usize>();
    let tail = &data[offset_of(first_small)..];
    let mut main = Vec::with_capacity(hl + tail.len());
    // companion header has no DDS magic
    main.extend_from_slice(&bytes[if alpha { 4 } else { 0 }..hl]);
    main.extend_from_slice(tail);
    write_atomic(&main_path, &main)?;
    written.push(main_path);
    let mut part = 0usize;
    for m in (0..first_small).rev() {
        part += 1;
        let p = suffixed(base, &format!(".{part}{suffix}"));
        write_atomic(&p, &data[offset_of(m)..offset_of(m + 1)])?;
        written.push(p);
    }
    remove_stale_parts(base, part + 1, suffix);
    Ok(written)
}

struct DecodedImage {
    width: u32,
    height: u32,
    /// Source image, kept unconverted until RGBA8 is actually needed
    /// (float normals never need it). `None` for float sources, whose
    /// pixels live in `floats`.
    img: Option<image::DynamicImage>,
    /// Present when the source was a float image (exported normals).
    floats: Option<Vec<f32>>,
}

/// `image` crate float -> u8 conversion (NaN maps to 255).
fn float_to_u8(v: f32) -> u8 {
    let clamped = if v < 1.0 { v.max(0.0) } else { 1.0 };
    (clamped * 255.0).round() as u8
}

impl DecodedImage {
    fn into_rgba8(mut self) -> Vec<u8> {
        let floats = self.floats.take();
        self.materialize(floats.as_deref())
    }
    /// Convert to RGBA8 now (the lazy step). `floats` is the taken
    /// float buffer for float sources, whose `img` is `None`.
    fn materialize(&mut self, floats: Option<&[f32]>) -> Vec<u8> {
        match self.img.take() {
            Some(image::DynamicImage::ImageRgba8(buf)) => buf.into_raw(),
            Some(img) => img.to_rgba8().into_raw(),
            None => floats
                .unwrap_or_default()
                .iter()
                .map(|v| float_to_u8(*v))
                .collect(),
        }
    }
}

/// Decode a TIFF/PNG (8/16-bit or float); RGBA8 conversion is lazy.
fn decode_image_file(path: &Path) -> Result<DecodedImage> {
    use image::GenericImageView as _;
    let bytes = std::fs::read(path)?;
    let img = image::load_from_memory(&bytes)
        .map_err(|e| TexError::msg(format!("cannot read {}: {e}", path.display())))?;
    let (width, height) = img.dimensions();
    let (img, floats) = match img {
        image::DynamicImage::ImageRgba32F(buf) => (None, Some(buf.into_raw())),
        image::DynamicImage::ImageRgb32F(buf) => (
            None,
            Some(
                buf.into_raw()
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .flat_map(|p| [p[0], p[1], p[2], 1.0])
                    .collect(),
            ),
        ),
        img => (Some(img), None),
    };
    Ok(DecodedImage {
        width,
        height,
        img,
        floats,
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

/// Import one TIFF/PNG as a KCD texture. Options mirror the exporter:
/// `separate_gloss` reads `<stem>_alpha.*` as the companion,
/// `save_raw_dds` writes one combined `.dds` instead of the split set,
/// `delete_sources` removes the input image(s) after success.
pub fn import(input: &Path, opts: &Options) -> Result<Vec<PathBuf>> {
    use crate::image::FormatProfile;
    use crate::tex::codec::{encode_dds, encode_dds_srgb, Target};

    let name = stem(input);
    let profile = FormatProfile::detect(&format!("{name}.png"));
    let mut decoded = decode_image_file(input)?;
    let (w, h) = (decoded.width, decoded.height);
    let floats = decoded.floats.take();
    // RGBA8 materialized on first need; float normals skip it entirely.
    let mut pixels: Option<Vec<u8>> = None;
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
    if alpha_plane.is_none() && !is_id {
        // merged gloss in the alpha channel splits back out
        if profile == FormatProfile::Normal
            && let Some(f) = &floats
            && f.as_chunks::<4>()
                .0
                .iter()
                .any(|p| float_to_u8(p[3]) != 255)
        {
            alpha_plane = Some(
                f.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| float_to_u8(p[3]))
                    .collect(),
            );
        }
        if alpha_plane.is_none() && floats.is_none() || profile != FormatProfile::Normal {
            let px = pixels.get_or_insert_with(|| decoded.materialize(floats.as_deref()));
            if px.as_chunks::<4>().0.iter().any(|p| p[3] != 255) {
                alpha_plane = Some(px.as_chunks::<4>().0.iter().map(|p| p[3]).collect());
            }
        }
    }

    let mut pixels = if profile == FormatProfile::Normal {
        unpack_normal(w, h, pixels.as_deref().unwrap_or(&[]), floats.as_deref())
    } else {
        pixels.unwrap_or_else(|| decoded.materialize(floats.as_deref()))
    };
    if profile != FormatProfile::Normal && alpha_plane.is_some() {
        for px in pixels.as_chunks_mut::<4>().0 {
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
    // Encode the alpha companion before writing anything:
    // its failure used to leave the main texture (and stale
    // parts already removed) as a partial import.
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

    std::fs::create_dir_all(&dir)?;

    let mut written = Vec::new();
    if opts.save_raw_dds {
        // one combined, unsplit .dds
        write_atomic(&base, &encoded)?;
        written.push(base.clone());
        // stale split parts would shadow the combined file in the game
        remove_stale_parts(&base, 1, "");
    } else {
        written.extend(write_split_dds(&encoded, &base, false)?);
    }

    if let Some(alpha_dds) = alpha_dds {
        if opts.save_raw_dds {
            let p = suffixed(&base, ".a");
            write_atomic(&p, &alpha_dds[4.min(alpha_dds.len())..])?;
            written.push(p);
        } else {
            written.extend(write_split_dds(&alpha_dds, &base, true)?);
        }
    } else {
        // no companion anymore: remove a stale one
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
            std::iter::once(input).chain(alpha_source.as_deref()),
        );
    }
    Ok(written)
}

/// All importable images of a folder (`.tif`/`.tiff`/`.png`, minus
/// `<stem>_alpha.*` companions, which are consumed by their colour map).
pub fn collect_import_inputs(dir: &Path, recursive: bool) -> Result<Vec<PathBuf>> {
    collect_matching(dir, recursive, |p| {
        has_ext(p, &["tif", "tiff", "png"]) && !stem(p).to_ascii_lowercase().ends_with("_alpha")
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
        "No .tif/.png files found",
        import,
    )
}
