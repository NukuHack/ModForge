//! Kingdom Come split-DDS loader.
//!
//! On disk a texture `foo.dds` is stored as:
//!
//! * `foo.dds` - full header plus the *smallest* mips
//! * `foo.dds.1..N` - header-less larger mips, `.1` being the next-larger one
//! * `foo.dds.a` - optional alpha/gloss texture, same scheme, header **without** the `DDS ` magic
//! * `foo.dds.1a..` - its larger mips
//!
//! The complete payload is therefore `[.N, ..., .2, .1, main]`.
use crate::tex::codec::MAX_DDS_BYTES;
use crate::tex::{Result, TexError};
use rusty_dds::{Dds, DdsView, SubresourceId};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 4] = b"DDS ";
const MAX_SPLIT: u32 = 63;

#[derive(Debug)]
pub struct KcdTexture {
    pub color: Dds,
    pub alpha: Option<Dds>,
    /// every `.N` colour file that was consumed
    pub color_mips: Vec<PathBuf>,
    /// every `.Na` alpha file that was consumed
    pub alpha_mips: Vec<PathBuf>,
    pub alpha_base: Option<PathBuf>,
}

pub(crate) fn suffixed(base: &Path, suffix: &str) -> PathBuf {
    let mut s = base.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Length of magic + header (+ DX10 extension) of a DDS image that *has* its magic.
pub(crate) fn header_len(buf: &[u8]) -> Result<usize> {
    if buf.len() < 128 || &buf[..4] != MAGIC {
        return Err(TexError::msg(
            "not a DDS file (bad magic or truncated header)",
        ));
    }
    let four_cc = &buf[84..88];
    if four_cc == b"DX10" {
        if buf.len() < 148 {
            return Err(TexError::msg("truncated DX10 DDS header"));
        }
        Ok(148)
    } else {
        Ok(128)
    }
}

fn collect_mips(base: &Path, alpha: bool) -> Result<(Vec<Vec<u8>>, Vec<PathBuf>)> {
    let mut chunks = Vec::new();
    let mut paths = Vec::new();
    for i in 1..=MAX_SPLIT {
        let p = suffixed(base, &format!(".{}{}", i, if alpha { "a" } else { "" }));
        if !p.is_file() {
            break;
        }
        chunks.push(std::fs::read(&p)?);
        paths.push(p);
    }
    chunks.reverse(); // .N first
    Ok((chunks, paths))
}

fn assemble(file: Vec<u8>, trimmed_magic: bool, chunks: &[Vec<u8>], what: &str) -> Result<Dds> {
    let main = if trimmed_magic {
        let mut v = Vec::with_capacity(file.len() + 4);
        v.extend_from_slice(MAGIC);
        v.extend_from_slice(&file);
        v
    } else {
        file
    };
    let hl = header_len(&main)?;
    let tail = &main[hl..]; // smallest mips, already in the main file
    let payload_len = chunks.iter().map(Vec::len).sum::<usize>() + tail.len();
    if payload_len > MAX_DDS_BYTES {
        return Err(TexError::msg(format!(
            "{what}: texture larger than {} MiB",
            MAX_DDS_BYTES >> 20
        )));
    }
    let fail = |e: rusty_dds::Error| {
        TexError::msg(format!(
            "{what}: failed to load all necessary MIP levels ({e})"
        ))
    };
    // Header via zero-copy view; payload assembled once, directly
    // into the owned Dds (read_limited would copy it a second time).
    let view = DdsView::parse(&main).map_err(fail)?;
    let mut data = Vec::with_capacity(payload_len);
    for c in chunks {
        data.extend_from_slice(c);
    }
    data.extend_from_slice(tail);
    let dds = Dds {
        header: view.header,
        header10: view.header10,
        data,
    };
    // The reader tolerates short payloads; verify the *last* mip is fully present.
    let mips = dds.header.mip_map_count.unwrap_or(1).max(1);
    dds.surface(SubresourceId::new(mips - 1, 0, 0))
        .map_err(fail)?;
    Ok(dds)
}

/// Assemble one split texture from in-memory parts (the Browser
/// Textures preview reads them out of a pak, where [`load`]'s
/// sibling-file walk cannot go): `main` is the `.dds` (or the
/// magic-trimmed `.dds.a` with `trimmed_magic`), `chunks` the
/// larger-mip payloads largest first (`.N` .. `.1` order, as
/// `collect_mips` returns them).
pub fn assemble_parts(main: Vec<u8>, trimmed_magic: bool, chunks: &[Vec<u8>]) -> Result<Dds> {
    assemble(
        main,
        trimmed_magic,
        chunks,
        if trimmed_magic {
            "alpha texture"
        } else {
            "colour texture"
        },
    )
}

pub fn load(base: &Path) -> Result<KcdTexture> {
    let main = std::fs::read(base)?;
    let (chunks, color_mips) = collect_mips(base, false)?;
    let color = assemble(main, false, &chunks, "colour texture")?;

    let alpha_path = suffixed(base, ".a");
    let (alpha, alpha_mips, alpha_base) = if alpha_path.is_file() {
        let (chunks, paths) = collect_mips(base, true)?;
        let dds = assemble(std::fs::read(&alpha_path)?, true, &chunks, "alpha texture")?;
        (Some(dds), paths, Some(alpha_path))
    } else {
        (None, Vec::new(), None)
    };
    Ok(KcdTexture {
        color,
        alpha,
        color_mips,
        alpha_mips,
        alpha_base,
    })
}
