//! KCD texture -> TIFF (+ optional raw DDS / separate gloss map).
//!
//! Behaviour follows KCDTextureExporter so existing modding workflows keep working:
//!  * BC5 normal maps: Z is reconstructed and the result is written as a 32-bit float TIFF
//!    (channel order / 2.2 packing identical to the reference tool).
//!  * `*_id` textures: stay bit-exact (no float round trip).
//!  * Everything else: 8-bit RGBA TIFF.
//!  * Alpha companion (`.a`): merged into the alpha channel, or written to `<stem>_alpha.tif`.
use crate::kcd::{self, KcdTexture};
use crate::{Result, TexError};
use rusty_dds::{Dds, DecodeContent, SubresourceId};
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use tiff::encoder::{colortype, TiffEncoder};

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub save_raw_dds: bool,
    pub separate_gloss: bool,
    pub delete_sources: bool,
    /// Output folder (used when `output_file` is `None`). `None` = next to the input.
    pub output_dir: Option<PathBuf>,
    /// Explicit output file (single-file mode).
    pub output_file: Option<PathBuf>,
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "texture".into())
}

fn is_srgb(dds: &Dds) -> bool {
    dds.get_dxgi_format()
        .map(|f| format!("{f:?}").to_ascii_lowercase().contains("srgb"))
        .unwrap_or(false)
}

fn write_all<F: FnOnce(&mut TiffEncoder<BufWriter<File>>) -> Result<()>>(
    path: &Path,
    f: F,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut enc = TiffEncoder::new(BufWriter::new(File::create(path)?))?;
    f(&mut enc)
}

/// Red channel of an alpha/gloss texture as 8-bit, resampled (nearest) to `w`x`h` if needed.
fn alpha_plane(a: &Dds, w: u32, h: u32) -> Result<Vec<u8>> {
    let img = a.decode_rgba8(SubresourceId::new(0, 0, 0))?;
    if img.width == w && img.height == h {
        return Ok(img.pixels.chunks_exact(4).map(|p| p[0]).collect());
    }
    let mut out = Vec::with_capacity((w * h) as usize);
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
    let dir = opts
        .output_dir
        .clone()
        .or_else(|| input.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let single_file = opts.output_file.as_deref();

    if single_file.is_some() && opts.separate_gloss && tex.alpha.is_some() {
        return Err(TexError::msg(
            "output must be a folder to separate the gloss map",
        ));
    }
    let mut written = Vec::new();

    // raw DDS
    let mut raw_overwrote_base = false;
    if opts.save_raw_dds {
        let target = single_file
            .map(Path::to_path_buf)
            .unwrap_or_else(|| dir.join(format!("{name}.dds")));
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
        raw_overwrote_base = target == input;
        written.push(target);
    }

    // decode colour
    let content = tex.color.decode_content()?;
    let is_normal = matches!(content, DecodeContent::Bc5UNorm | DecodeContent::Bc5SNorm);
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
        let p = dir.join(format!("{name}_alpha.tif"));
        write_all(&p, |e| Ok(e.write_image::<colortype::Gray8>(w, h, a8)?))?;
        written.push(p);
    }
    let merge_alpha = if opts.separate_gloss {
        None
    } else {
        alpha8.as_deref()
    };

    let out_path = single_file
        .map(Path::to_path_buf)
        .unwrap_or_else(|| dir.join(format!("{name}.tif")));
    if is_normal && !is_id {
        let f = tex.color.decode_rgba_f32(id0)?;
        let mut px = normal_to_float_rgba(&f.pixels);
        if let Some(a) = merge_alpha {
            for (i, v) in a.iter().enumerate() {
                px[i * 4 + 3] = *v as f32 / 255.0;
            }
        }
        write_all(&out_path, |e| {
            Ok(e.write_image::<colortype::RGBA32Float>(w, h, &px)?)
        })?;
    } else {
        let mut img = tex.color.decode_rgba8(id0)?;
        if let Some(a) = merge_alpha {
            for (i, v) in a.iter().enumerate() {
                img.pixels[i * 4 + 3] = *v;
            }
        }
        write_all(&out_path, |e| {
            Ok(e.write_image::<colortype::RGBA8>(w, h, &img.pixels)?)
        })?;
    }
    written.push(out_path);

    // cleanup only after everything succeeded
    if opts.delete_sources {
        for p in tex.color_mips.iter().chain(tex.alpha_mips.iter()) {
            let _ = std::fs::remove_file(p);
        }
        if let Some(a) = &tex.alpha_base {
            let _ = std::fs::remove_file(a);
        }
        if !raw_overwrote_base {
            let _ = std::fs::remove_file(input);
        }
    }
    Ok(written)
}

/// All `.dds` files of a folder (the split parts `.dds.1`, `.dds.a`, … do not end in `.dds` and are skipped).
pub fn collect_inputs(dir: &Path, recursive: bool) -> Result<Vec<PathBuf>> {
    fn walk(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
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
                o.output_file = None;
                o.output_dir = match output_dir {
                    Some(root) => {
                        let rel = file.parent().and_then(|p| p.strip_prefix(input_dir).ok());
                        Some(rel.map_or_else(|| root.to_path_buf(), |r| root.join(r)))
                    }
                    None => None,
                };
                let r =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| convert(file, &o)))
                        .unwrap_or_else(|_| Err(TexError::msg("internal error (panic)")));
                results.lock().unwrap().push((file.clone(), r));
            });
        }
    });
    let mut v = results.into_inner().unwrap();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(v)
}
