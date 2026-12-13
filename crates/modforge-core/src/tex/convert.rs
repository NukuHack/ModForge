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

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub save_raw_dds: bool,
    pub separate_gloss: bool,
    pub delete_sources: bool,
    pub output: Output,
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
        let p = dir.join(format!("{name}_alpha.tif"));
        write_all(&p, |e| Ok(e.write_image::<colortype::Gray8>(w, h, a8)?))?;
        written.push(p);
    }
    let merge_alpha = if opts.separate_gloss {
        None
    } else {
        alpha8.as_deref()
    };

    let out_path = single_file.map_or_else(|| dir.join(format!("{name}.tif")), Path::to_path_buf);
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
        write_all(&out_path, |e| {
            Ok(e.write_image::<colortype::RGBA32Float>(w, h, &px)?)
        })?;
    } else {
        let mut img = crate::tex::codec::decode_dds_obj(&tex.color)?;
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
