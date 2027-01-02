//! Files detail builders and raw-section parameter types,
//! split out of `files.rs` (pure move): worker-side detail
//! construction, texture decode/export helpers, XML
//! summary/tree/field rendering helpers.

use super::{
    attr_rows, hex_dump, muted_small, BrowserKind, FileDetail, FilePreview, GenericXml,
    IndexedFile, PathBuf, XmlNode, PREVIEW_CAP, TEXT_PREVIEW_CHARS, WARNING,
};
use modforge_core::files::{read_indexed, read_indexed_prefix};

/// Read + parse one file's preview/detail. Runs on a worker
/// thread (see `open_file`); pure given the indexed entry.
pub(super) fn build_file_detail(entry: &IndexedFile, hex_only: bool) -> FileDetail {
    let note = |preview| FileDetail {
        preview,
        xml: None,
        novel: Vec::new(),
        saved_text: None,
        dirty: false,
        show_raw: false,
        text: None,
        hex_only,
        movie: None,
        crch: None,
        binary_note: None,
    };
    if hex_only {
        // Lua raw section: hex of the saved file, paged
        // with Load next like any binary preview.
        let preview = match read_indexed_prefix(entry, 512) {
            Ok(bytes) => FilePreview::Hex {
                loaded: bytes.len(),
                text: hex_dump(&bytes),
            },
            Err(e) => FilePreview::Note(format!("Cannot read: {e}")),
        };
        return note(preview);
    }
    if entry.size > PREVIEW_CAP {
        // Movies over the cap still get header metadata
        // from a 4 KiB prefix (a .bk2 is routinely bigger
        // than the preview cap); hex pages in below it.
        if modforge_core::movie::is_movie_file(&entry.inner) {
            return match read_indexed_prefix(entry, modforge_core::movie::MOVIE_HEADER_BYTES) {
                Ok(bytes) => {
                    let movie =
                        modforge_core::movie::movie_metadata(&entry.inner, &bytes, entry.size);
                    let shown = bytes.len().min(512);
                    FileDetail {
                        preview: FilePreview::Hex {
                            loaded: shown,
                            text: hex_dump(&bytes[..shown]),
                        },
                        xml: None,
                        novel: Vec::new(),
                        saved_text: None,
                        dirty: false,
                        show_raw: false,
                        text: None,
                        hex_only,
                        movie,
                        crch: None,
                        binary_note: None,
                    }
                }
                Err(e) => note(FilePreview::Note(format!("Cannot read: {e}"))),
            };
        }
        // CrCh models over the cap still get chunk-table
        // metadata from a table-sized prefix (geometry is
        // never read for the preview); hex below it.
        if modforge_core::crch::is_crch_file(&entry.inner) {
            return match read_indexed_prefix(entry, modforge_core::crch::CRCH_TABLE_BYTES) {
                Ok(bytes) => {
                    let crch = modforge_core::crch::crch_metadata(&entry.inner, &bytes, entry.size);
                    let shown = bytes.len().min(512);
                    FileDetail {
                        preview: FilePreview::Hex {
                            loaded: shown,
                            text: hex_dump(&bytes[..shown]),
                        },
                        xml: None,
                        novel: Vec::new(),
                        saved_text: None,
                        dirty: false,
                        show_raw: false,
                        text: None,
                        hex_only,
                        movie: None,
                        crch,
                        binary_note: None,
                    }
                }
                Err(e) => note(FilePreview::Note(format!("Cannot read: {e}"))),
            };
        }
        // Binary files still page in as hex; text/XML over
        // the cap stays a note (clone/extract work either way).
        let prefix = read_indexed_prefix(entry, 512).unwrap_or_default();
        let binary_note = modforge_core::crch::geom_cache_note(&entry.inner, &prefix);
        let preview = if modforge_core::xml::decode_bytes(&prefix).is_none_or(|t| t.contains('\0'))
            && !prefix.is_empty()
        {
            FilePreview::Hex {
                loaded: prefix.len(),
                text: hex_dump(&prefix),
            }
        } else {
            FilePreview::Note(format!(
                "Too large to preview ({}); clone/extract still work.",
                modforge_core::util::human_bytes(entry.size)
            ))
        };
        let mut detail = note(preview);
        detail.binary_note = binary_note;
        return detail;
    }
    match read_indexed(entry) {
        Ok(bytes) => {
            let xml = if entry.is_xml_like() {
                GenericXml::parse(&bytes)
            } else {
                None
            };
            let (preview, saved_text, novel) = if let Some(doc) = &xml {
                let text = doc.serialize();
                (
                    FilePreview::Text {
                        truncated: text.chars().count() > TEXT_PREVIEW_CHARS,
                        text: truncate_chars(&text, TEXT_PREVIEW_CHARS),
                    },
                    Some(text),
                    doc.novel_shapes(),
                )
            } else if let Some(text) =
                modforge_core::xml::decode_bytes(&bytes).filter(|t| !t.contains('\0'))
            {
                (
                    FilePreview::Text {
                        truncated: text.chars().count() > TEXT_PREVIEW_CHARS,
                        text: truncate_chars(&text, TEXT_PREVIEW_CHARS),
                    },
                    None,
                    Vec::new(),
                )
            } else {
                (
                    FilePreview::Hex {
                        loaded: bytes.len().min(512),
                        text: hex_dump(&bytes[..bytes.len().min(512)]),
                    },
                    None,
                    Vec::new(),
                )
            };
            FileDetail {
                preview,
                xml,
                novel,
                saved_text,
                dirty: false,
                show_raw: false,
                text: None,
                hex_only,
                movie: modforge_core::movie::movie_metadata(&entry.inner, &bytes, entry.size),
                crch: modforge_core::crch::crch_metadata(&entry.inner, &bytes, entry.size),
                binary_note: modforge_core::crch::geom_cache_note(&entry.inner, &bytes),
            }
        }
        Err(e) => note(FilePreview::Note(format!("Cannot read: {e}"))),
    }
}

/// Manual zoom ceiling (512×): high enough that scroll /
/// percent zoom starting from a small mip's fit scale
/// (a 1×1 mip fits a 320px viewport at 320×) never clamps
/// *down* on the first step.
pub(super) const MAX_TEX_ZOOM: f32 = 512.0;

/// Scale that fits `tex_size` inside `viewport`, filling
/// it: large images shrink, small ones (a deep mip level)
/// scale *up* without a cap — a 32×32 mip in a 320px-high
/// viewport fits at 10×, not at a capped 4×. When the
/// upscale is at least 2× and the integer scale below it
/// still fills ≥90% as much, snap to that integer so
/// pixels stay uniform (crisp); otherwise keep the exact
/// fill scale (nearest sampling past 200% keeps it crisp
/// enough). Degenerate sizes fit at 1×.
#[must_use]
pub(super) fn fit_scale(viewport: egui::Vec2, tex_size: egui::Vec2) -> f32 {
    if viewport.x <= 0.0 || viewport.y <= 0.0 || tex_size.x <= 0.0 || tex_size.y <= 0.0 {
        return 1.0;
    }
    let raw = (viewport.x / tex_size.x).min(viewport.y / tex_size.y);
    if raw >= 2.0 {
        let integer = raw.floor();
        if integer >= raw * 0.9 {
            return integer;
        }
    }
    raw
}

/// Draw one texture centred in `rect` over a checkerboard
/// (alpha reads as transparency), clipped to `rect` — the
/// preview viewport and every compare mode share it.
pub(super) fn draw_texture_in_rect(
    ui: &egui::Ui,
    rect: egui::Rect,
    center: egui::Pos2,
    handle: &egui::TextureHandle,
    tex_size: egui::Vec2,
    scale: f32,
    pan: egui::Vec2,
) {
    if !rect.is_positive() {
        return;
    }
    let img_size = tex_size * scale;
    let img_rect = egui::Rect::from_center_size(center + pan, img_size);
    let painter = ui.painter_at(rect);
    let visible = img_rect.intersect(rect);
    if visible.is_positive() {
        const CELL: f32 = 16.0;
        let light = egui::Color32::from_gray(96);
        let dark = egui::Color32::from_gray(64);
        painter.rect_filled(visible, 0.0, dark);
        let x0 = ((visible.left() - img_rect.left()) / CELL).floor() as i64;
        let x1 = ((visible.right() - img_rect.left()) / CELL).ceil() as i64;
        let y0 = ((visible.top() - img_rect.top()) / CELL).floor() as i64;
        let y1 = ((visible.bottom() - img_rect.top()) / CELL).ceil() as i64;
        for cy in y0..y1 {
            for cx in x0..x1 {
                if (cx + cy).rem_euclid(2) == 0 {
                    let cell = egui::Rect::from_min_size(
                        img_rect.min + egui::vec2(cx as f32 * CELL, cy as f32 * CELL),
                        egui::vec2(CELL, CELL),
                    )
                    .intersect(visible);
                    painter.rect_filled(cell, 0.0, light);
                }
            }
        }
    }
    painter.image(
        handle.id(),
        img_rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
}

/// Assemble a texture set's colour (and alpha companion)
/// DDS from its indexed parts. Alpha-only sets return the
/// companion as the colour. Raster textures error here —
/// they have no DDS to assemble.
fn assemble_texture_dds(
    set: &[IndexedFile],
) -> Result<(modforge_core::tex::Dds, Option<modforge_core::tex::Dds>), String> {
    use modforge_core::tex::set::{part_kind, PartKind};
    let mut color_main = None;
    let mut alpha_main = None;
    let mut color_chunks: Vec<(u32, &IndexedFile)> = Vec::new();
    let mut alpha_chunks: Vec<(u32, &IndexedFile)> = Vec::new();
    for member in set {
        match part_kind(&member.inner) {
            Some((_, PartKind::Main)) => color_main = Some(member),
            Some((_, PartKind::AlphaMain)) => alpha_main = Some(member),
            Some((_, PartKind::Colour(n))) => color_chunks.push((n, member)),
            Some((_, PartKind::Alpha(n))) => alpha_chunks.push((n, member)),
            _ => {}
        }
    }
    let assemble = |main: &IndexedFile,
                    chunks: &mut Vec<(u32, &IndexedFile)>,
                    trimmed: bool|
     -> Result<modforge_core::tex::Dds, String> {
        chunks.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
        let main_bytes = read_indexed(main).map_err(|e| e.to_string())?;
        let mut chunk_bytes = Vec::with_capacity(chunks.len());
        for (_, chunk) in chunks.iter() {
            chunk_bytes.push(read_indexed(chunk).map_err(|e| e.to_string())?);
        }
        modforge_core::tex::kcd::assemble_parts(main_bytes, trimmed, &chunk_bytes)
            .map_err(|e| e.to_string())
    };
    match color_main {
        Some(main) => {
            let color = assemble(main, &mut color_chunks, false)?;
            let alpha = match alpha_main {
                Some(alpha) => Some(assemble(alpha, &mut alpha_chunks, true)?),
                None => None,
            };
            Ok((color, alpha))
        }
        None => match alpha_main {
            Some(main) => Ok((assemble(main, &mut alpha_chunks, true)?, None)),
            None => Err("no main .dds (or .dds.a) in this split set".to_owned()),
        },
    }
}

/// Export one texture set to image bytes (detail Save-as
/// and bulk export share this): DDS sets through the tex
/// engine's exporter, raster textures re-encoded plainly.
pub(super) fn export_texture_set(
    set: &[IndexedFile],
    inner: &str,
    format: modforge_core::tex::convert::ImageFormat,
) -> Result<Vec<u8>, String> {
    if set.len() == 1 && !modforge_core::files::is_split_dds_member(&set[0].inner) {
        let bytes = read_indexed(&set[0]).map_err(|e| e.to_string())?;
        let rgba = modforge_core::tex::codec::decode_raster(&bytes).map_err(|e| e.to_string())?;
        return modforge_core::tex::convert::encode_raster(&rgba, format)
            .map_err(|e| e.to_string());
    }
    let (color, alpha) = assemble_texture_dds(set)?;
    let is_id = inner
        .rsplit('/')
        .next()
        .unwrap_or(inner)
        .to_ascii_lowercase()
        .contains("_id.dds");
    let outputs =
        modforge_core::tex::convert::encode_export(&color, alpha.as_ref(), is_id, format, false)
            .map_err(|e| e.to_string())?;
    outputs
        .into_iter()
        .find(|(suffix, _)| suffix.is_empty())
        .map(|(_, bytes)| bytes)
        .ok_or_else(|| "export produced no image".to_owned())
}

/// Decode the selected texture, assembling its split-DDS
/// set from the indexed parts (pak or loose). The colour
/// main wins; an alpha-only set previews the alpha
/// companion. Returns every mip level plus a
/// format/parts/diagnosis note, or the reason no preview
/// is possible. Classification, format detection and set
/// diagnosis are the typed set unit's — the same facts
/// `--validate` and `tex info` report.
/// List thumbnail for one texture row: smallest-mip
/// decode from the main part alone (split `.1..N` larger
/// mips are never read); raster textures downscale after
/// a size-capped decode. `None` = placeholder.
pub(super) fn decode_thumbnail_entry(
    entry: &IndexedFile,
) -> Option<modforge_core::tex::codec::Rgba> {
    use modforge_core::tex::set::{part_kind, PartKind};
    if entry.size > 64 * 1024 * 1024 {
        return None;
    }
    let bytes = read_indexed(entry).ok()?;
    match part_kind(&entry.inner) {
        Some((_, PartKind::Main)) => {
            modforge_core::tex::thumbnail::decode_thumbnail_dds(&bytes, false, 48).ok()
        }
        Some((_, PartKind::AlphaMain)) => {
            modforge_core::tex::thumbnail::decode_thumbnail_dds(&bytes, true, 48).ok()
        }
        Some(_) => None,
        None => {
            let rgba = modforge_core::tex::codec::decode_raster(&bytes).ok()?;
            // Opaque like DDS thumbnails: the row shows
            // RGB, alpha/gloss must not premultiply it away.
            let mut thumb = modforge_core::tex::thumbnail::downscale(rgba, 48);
            modforge_core::tex::thumbnail::make_opaque(&mut thumb);
            Some(thumb)
        }
    }
}

pub(super) fn decode_texture_set(
    set: Vec<IndexedFile>,
) -> Result<(Vec<modforge_core::tex::codec::Rgba>, String), String> {
    use modforge_core::tex::set::{
        chains_from_members, diagnose_set, part_kind, OrphanPolicy, PartKind,
    };
    // Raster texture (.tif/.tiff): single file, no set.
    if set.len() == 1 && !modforge_core::files::is_split_dds_member(&set[0].inner) {
        let entry = &set[0];
        if entry.size > 512 * 1024 * 1024 {
            return Err(format!(
                "Preview unavailable: texture is {} (clone/extract still work).",
                modforge_core::util::human_bytes(entry.size)
            ));
        }
        let bytes = read_indexed(entry).map_err(|e| format!("Preview unavailable: {e}"))?;
        let rgba = modforge_core::tex::codec::decode_raster(&bytes)
            .map_err(|e| format!("Preview unavailable: {e}"))?;
        let note = format!("{}×{} · raster texture", rgba.width, rgba.height);
        return Ok((vec![rgba], note));
    }
    let members: Vec<(String, u64)> = set
        .iter()
        .map(|member| (member.inner.clone(), member.size))
        .collect();
    let mut color_main = None;
    let mut alpha_main = None;
    let mut color_chunks: Vec<(u32, IndexedFile)> = Vec::new();
    let mut alpha_chunks: Vec<(u32, IndexedFile)> = Vec::new();
    for member in set {
        match part_kind(&member.inner) {
            Some((_, PartKind::Main)) => color_main = Some(member),
            Some((_, PartKind::AlphaMain)) => alpha_main = Some(member),
            Some((_, PartKind::Colour(n))) => color_chunks.push((n, member)),
            Some((_, PartKind::Alpha(n))) => alpha_chunks.push((n, member)),
            // Inert parts are diagnosed below, never assembled.
            _ => {}
        }
    }
    let alpha_present = alpha_main.is_some() || !alpha_chunks.is_empty();
    let alpha_entry = alpha_main.clone();
    let (main, mut chunks, trimmed_magic, alpha_only) = match color_main {
        Some(main) => (main, color_chunks, false, false),
        None => match alpha_main {
            Some(main) => (main, alpha_chunks, true, true),
            None => {
                return Err(
                    "Preview unavailable: no main .dds (or .dds.a) in this split set.".to_owned(),
                );
            }
        },
    };
    // Largest mip first (.N .. .1), as assembly expects.
    chunks.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    let total: u64 = members.iter().map(|(_, size)| size).sum();
    if total > 512 * 1024 * 1024 {
        return Err(format!(
            "Preview unavailable: texture set is {} (clone/extract still work).",
            modforge_core::util::human_bytes(total)
        ));
    }
    let part_count = members.len();
    let main_bytes = read_indexed(&main).map_err(|e| format!("Preview unavailable: {e}"))?;
    let mut chunk_bytes = Vec::with_capacity(chunks.len());
    for (_, chunk) in &chunks {
        chunk_bytes.push(read_indexed(chunk).map_err(|e| format!("Preview unavailable: {e}"))?);
    }
    // Diagnosis from names+sizes+header prefixes (alpha
    // prefix only: the companion payload is not previewed).
    let alpha_prefix = alpha_entry.as_ref().and_then(|entry| {
        read_indexed_prefix(entry, 144)
            .ok()
            .map(|b| (b, entry.size))
    });
    let (colour_chain, alpha_chain) = chains_from_members(
        members.iter().map(|(name, size)| (name.as_str(), *size)),
        (!alpha_only).then_some((&main_bytes[..main_bytes.len().min(148)], main.size)),
        if alpha_only {
            Some((&main_bytes[..main_bytes.len().min(144)], main.size))
        } else {
            alpha_prefix
                .as_ref()
                .map(|(bytes, size)| (bytes.as_slice(), *size))
        },
    );
    let problems = diagnose_set(
        &colour_chain,
        &alpha_chain,
        OrphanPolicy::Report,
        &|_, _| false,
    );
    let header = if alpha_only {
        alpha_chain.header.as_ref()
    } else {
        colour_chain.header.as_ref()
    };
    let dds = modforge_core::tex::kcd::assemble_parts(main_bytes, trimmed_magic, &chunk_bytes)
        .map_err(|e| format!("Preview unavailable: {e}"))?;
    let mips = modforge_core::tex::codec::decode_dds_mips_obj(&dds)
        .map_err(|e| format!("Preview unavailable: {e}"))?;
    let format = header.and_then(|h| h.format.as_ref()).map_or_else(
        || modforge_core::tex::codec::dds_info(&dds),
        |f| {
            let header = header.expect("format came from the header");
            format!(
                "{} · {}×{} · {} mip(s)",
                f.label,
                header.width,
                header.height,
                header.mips.unwrap_or(1)
            )
        },
    );
    let mut note = format!(
        "{format} · {} · {}",
        if part_count > 1 {
            format!("split set of {part_count} part(s)")
        } else {
            "single DDS".to_owned()
        },
        modforge_core::util::human_bytes(total)
    );
    if alpha_only {
        note.push_str(" · alpha companion (no colour main in set)");
    } else if alpha_present {
        note.push_str(" · alpha companion present (not shown; clone/extract carry the whole set)");
    }
    if let Some(header) = header {
        for odd in &header.notes {
            use std::fmt::Write as _;
            let _ = write!(note, " · {odd}");
        }
    }
    for problem in &problems {
        use std::fmt::Write as _;
        let _ = write!(note, " · ⚠ {problem}");
    }
    Ok((mips, note))
}

/// Which file actions a raw section renders above its
/// header. `ExtractCopyOnly` is for kinds whose typed
/// detail already clones correctly (ADB: typed-edited
/// bytes, `Data/` prefix stripped) — a second clone
/// button copying the saved file would be a trap.
/// One kind detail's raw section parameters.
#[derive(Debug, Clone, Copy)]
pub(in crate::pages) struct RawSection {
    pub kind: BrowserKind,
    pub height: f32,
    pub hex_only: bool,
    pub actions: RawActions,
    pub typed_dirty: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::pages) enum RawActions {
    Full,
    ExtractCopyOnly,
    None,
}

/// One row detail's raw section parameters: the row
/// identity and anchor, the containing-file label shown
/// while resolving, dirty guards, and how to resolve
/// the containing file on a worker when expanded.
pub(in crate::pages) struct RowRawRequest<'a> {
    pub key: crate::app::RowRawKey,
    pub anchor: modforge_core::row_anchor::RowAnchor,
    pub containing: String,
    pub typed_dirty: bool,
    pub stale_note: Option<String>,
    pub resolve: RowResolve<'a>,
}

/// Containing-file resolution inputs, borrowed for the
/// frame; cloned only when the worker actually spawns.
pub(in crate::pages) enum RowResolve<'a> {
    Item {
        root: PathBuf,
        root_is_mod: bool,
        item: &'a modforge_core::model::ModItem,
    },
    Lang {
        root: PathBuf,
        language: modforge_core::language::Language,
        key: &'a str,
    },
}

/// Which typed pool a saved containing file belongs to.
pub(super) enum RowPoolSource {
    BaseGame,
    Mod(usize),
    /// Save-as elsewhere: a copy, no pool refresh.
    Unknown,
}

impl RowPoolSource {
    pub(super) const fn from_mod_index(source: Option<usize>) -> Self {
        match source {
            Some(index) => RowPoolSource::Mod(index),
            None => RowPoolSource::BaseGame,
        }
    }
}

/// Owned form of [`RowResolve`] for the worker thread.
pub(super) enum RowResolveJob {
    Item {
        root: PathBuf,
        root_is_mod: bool,
        item: Box<modforge_core::model::ModItem>,
    },
    Lang {
        root: PathBuf,
        language: modforge_core::language::Language,
        key: String,
    },
}

/// Bounded typed summary of an XML file for the Files
/// preview: root + key attributes, then the child shape
/// (material textures / ADB section counts / table rows).
/// Deterministic order; derived from the parsed detail,
/// so raw edits update it live.
pub(super) fn xml_summary_lines(kind: BrowserKind, root: &XmlNode) -> Vec<String> {
    let mut lines = Vec::new();
    let attrs: Vec<String> = root
        .attrs
        .iter()
        .take(6)
        .map(|(name, value)| format!("{name}=\"{value}\""))
        .collect();
    lines.push(if attrs.is_empty() {
        format!("<{}>", root.tag)
    } else {
        format!("<{} {}>", root.tag, attrs.join(" "))
    });
    if kind == BrowserKind::Materials {
        let mut textures: Vec<String> = Vec::new();
        fn collect_textures(node: &XmlNode, out: &mut Vec<String>) {
            if node.tag.eq_ignore_ascii_case("Texture") {
                let map = node.attr("Map").unwrap_or("?");
                let file = node.attr("File").unwrap_or("");
                if !file.is_empty() {
                    out.push(format!("{map}: {file}"));
                }
            }
            for child in &node.children {
                collect_textures(child, out);
            }
        }
        collect_textures(root, &mut textures);
        let total = textures.len();
        lines.extend(textures.into_iter().take(12));
        if total > 12 {
            lines.push(format!("… and {} more texture(s)", total - 12));
        }
    } else {
        // Child tag counts, sorted by tag (never
        // collection iteration order).
        let mut counts: Vec<(&str, usize)> = Vec::new();
        for child in &root.children {
            match counts.iter_mut().find(|(tag, _)| *tag == child.tag) {
                Some((_, count)) => *count += 1,
                None => counts.push((&child.tag, 1)),
            }
        }
        counts.sort_by(|a, b| a.0.cmp(b.0));
        if !counts.is_empty() {
            lines.push(
                counts
                    .iter()
                    .map(|(tag, count)| format!("{tag} ×{count}"))
                    .collect::<Vec<_>>()
                    .join(" · "),
            );
        }
    }
    lines
}

/// One typed scene field: fixed label column (layout never
/// shifts while typing), the attribute edited in place.
/// Transform fields warn inline while non-numeric — typing
/// through intermediate states stays possible, the warning
/// is the guard, like the summary's.
pub(super) fn scene_field_ui(
    ui: &mut egui::Ui,
    node: &mut XmlNode,
    field: &modforge_core::formats::SceneField,
) -> bool {
    let Some((_, value)) = node.attrs.iter_mut().find(|(name, _)| *name == field.attr) else {
        return false;
    };
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_sized([110.0, 20.0], egui::Label::new(&field.attr));
        let width = (ui.available_width() - 24.0).max(80.0);
        if ui
            .add(egui::TextEdit::singleline(value).desired_width(width))
            .changed()
        {
            changed = true;
        }
        if field.numeric && !modforge_core::formats::valid_transform(value) {
            ui.label(egui::RichText::new("⚠").color(WARNING))
                .on_hover_text("Not a numeric vector (e.g. 1,2,3)");
        }
    });
    changed
}

pub(super) enum FileAction {
    OpenEditor,
    ShowInFiles,
    Save,
    SaveAs,
    CopyXml,
    Clone,
    Extract,
    ExportGlb,
    OpenBlender,
}

pub(super) fn truncate_chars(text: &str, max: usize) -> String {
    text.char_indices()
        .nth(max)
        .map_or_else(|| text.to_owned(), |(i, _)| text[..i].to_owned())
}

/// Row anchor threaded through the XML tree: remaining
/// child-index path from the current node to the
/// highlighted row element (empty slice = this node is
/// the row), plus the scroll-once flag. Ancestors on
/// the path open by default under a fresh id, so a node
/// the user collapsed in another file cannot hide it.
pub(super) struct XmlAnchor<'a> {
    pub(super) path: Option<&'a [usize]>,
    pub(super) scroll_pending: &'a mut bool,
}

/// Recursive structured XML editor. Returns true when this
/// element should be removed by its parent. Children render
/// inside collapsing headers (closed by default below the
/// root), so huge trees only build what's expanded.
pub(super) fn xml_element_ui(
    ui: &mut egui::Ui,
    node: &mut XmlNode,
    // Reused path buffer (push child index, recurse, truncate):
    // a format! per node per frame was thousands of allocs on
    // big table XML.
    path: &mut String,
    is_root: bool,
    drafts: &mut std::collections::HashMap<String, (String, String)>,
    changed: &mut bool,
    anchor: &mut XmlAnchor<'_>,
) -> bool {
    let mut remove_self = false;
    let highlighted = anchor.path.is_some_and(<[usize]>::is_empty);
    let header = if node.children.is_empty() {
        node.summary()
    } else {
        format!("{} ({} children)", node.tag, node.children.len())
    };
    let header = if highlighted {
        egui::RichText::new(header)
            .strong()
            .background_color(WARNING)
            .color(egui::Color32::BLACK)
    } else {
        egui::RichText::new(header)
    };
    let on_anchor_path = anchor.path.is_some();
    let response = egui::CollapsingHeader::new(header)
        .id_salt((path.as_str(), on_anchor_path))
        .default_open(is_root || anchor.path.is_some_and(|path| !path.is_empty()))
        .show(ui, |ui| {
            // Attributes, Materials-style rows.
            let row_width = ui.available_width();
            *changed |= attr_rows(ui, &mut node.attrs);
            // Text content (leaf text, or mixed text kept as-is).
            if !node.text.trim().is_empty() || node.children.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_sized([240.0, 20.0], egui::Label::new("text"));
                    let field_width = (row_width - 240.0 - ui.spacing().item_spacing.x).max(80.0);
                    if ui
                        .add(
                            egui::TextEdit::multiline(&mut node.text)
                                .desired_width(field_width)
                                .desired_rows(2),
                        )
                        .changed()
                    {
                        *changed = true;
                    }
                });
            }
            // Add attribute / child element / remove element.
            // No alloc on the hot path: the draft almost
            // always exists after the first frame.
            if !drafts.contains_key(path.as_str()) {
                drafts.insert(path.clone(), (String::new(), String::new()));
            }
            let draft = drafts.get_mut(path.as_str()).expect("draft inserted");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut draft.0)
                        .hint_text("new attribute")
                        .desired_width(180.0),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut draft.1)
                        .hint_text("value")
                        .desired_width(180.0),
                );
                if ui.button("Add attribute").clicked()
                    && modforge_core::util::is_xml_name(draft.0.trim())
                {
                    let name = draft.0.trim().to_owned();
                    let value = std::mem::take(&mut draft.1);
                    node.set_attr(&name, value);
                    draft.0.clear();
                    *changed = true;
                }
                if ui.button("Add element").clicked()
                    && modforge_core::util::is_xml_name(draft.0.trim())
                {
                    node.children.push(XmlNode::new(draft.0.trim().to_owned()));
                    draft.0.clear();
                    *changed = true;
                }
                if !is_root && ui.button("Remove element").clicked() {
                    remove_self = true;
                    *changed = true;
                }
            });
            let mut remove_child: Option<usize> = None;
            let base = path.len();
            for (i, child) in node.children.iter_mut().enumerate() {
                path.truncate(base);
                use std::fmt::Write as _;
                let _ = write!(path, "/{i}");
                let child_path = match anchor.path {
                    Some([next, rest @ ..]) if *next == i => Some(rest),
                    _ => None,
                };
                if xml_element_ui(
                    ui,
                    child,
                    path,
                    false,
                    drafts,
                    changed,
                    &mut XmlAnchor {
                        path: child_path,
                        scroll_pending: anchor.scroll_pending,
                    },
                ) {
                    remove_child = Some(i);
                }
            }
            path.truncate(base);
            if let Some(i) = remove_child {
                node.children.remove(i);
            }
        });
    if highlighted && *anchor.scroll_pending {
        response
            .header_response
            .scroll_to_me(Some(egui::Align::Center));
        *anchor.scroll_pending = false;
    }
    remove_self
}

/// One XSD form field row: label (+ required `*`, type),
/// typed editor, live problem. Edits collect into
/// `edits` (path, attr, value) for the caller to apply.
pub(super) fn xsd_field_ui(
    ui: &mut egui::Ui,
    location: &str,
    row: &modforge_core::xsd::XsdFormRow,
    field: &modforge_core::xsd::XsdFormField,
    edits: &mut Vec<(Vec<usize>, String, Option<String>)>,
) {
    use modforge_core::xsd::FormFieldKind;
    let attr = &field.attr;
    ui.horizontal(|ui| {
        ui.add_sized(
            [150.0, 20.0],
            egui::Label::new(format!(
                "{}{} ({})",
                attr.name,
                if attr.required { " *" } else { "" },
                attr.ty
            )),
        );
        match (&field.value, attr.field_kind()) {
            (None, _) => {
                muted_small(ui, "(absent)");
                if ui.button("Add").clicked() {
                    let value = attr
                        .fixed
                        .clone()
                        .or_else(|| attr.default.clone())
                        .or_else(|| attr.enumeration.first().cloned())
                        .unwrap_or_default();
                    edits.push((row.path.clone(), attr.name.clone(), Some(value)));
                }
            }
            (Some(value), FormFieldKind::Enum) => {
                let mut chosen = value.clone();
                egui::ComboBox::from_id_salt(("xsd_enum", location, &row.path, &attr.name))
                    .selected_text(chosen.clone())
                    .show_ui(ui, |ui| {
                        for option in &attr.enumeration {
                            ui.selectable_value(&mut chosen, option.clone(), option);
                        }
                    });
                if chosen != *value {
                    edits.push((row.path.clone(), attr.name.clone(), Some(chosen)));
                }
            }
            (Some(value), FormFieldKind::Boolean) => {
                let mut checked = matches!(value.as_str(), "true" | "1");
                if ui.checkbox(&mut checked, "").changed() {
                    edits.push((
                        row.path.clone(),
                        attr.name.clone(),
                        Some(if checked { "true" } else { "false" }.into()),
                    ));
                }
            }
            (Some(value), _) => {
                let mut text = value.clone();
                let width = (ui.available_width() - 70.0).max(80.0);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut text)
                        .desired_width(width)
                        .id(egui::Id::unique((
                            "xsd_field",
                            location,
                            &row.path,
                            &attr.name,
                        ))),
                );
                if response.changed() {
                    edits.push((row.path.clone(), attr.name.clone(), Some(text)));
                }
            }
        }
        if field.value.is_some() && !attr.required && ui.button("✕").clicked() {
            edits.push((row.path.clone(), attr.name.clone(), None));
        }
    });
    if let Some(problem) = &field.problem {
        ui.label(
            egui::RichText::new(format!("⚠ {problem}"))
                .color(WARNING)
                .size(12.0),
        );
    }
    if let Some(pattern) = &attr.pattern {
        muted_small(ui, format!("pattern {pattern} (not verified)"));
    }
}

#[cfg(test)]
mod tests {
    use super::fit_scale;

    fn fit(viewport: (f32, f32), tex: (f32, f32)) -> f32 {
        fit_scale(egui::vec2(viewport.0, viewport.1), egui::vec2(tex.0, tex.1))
    }

    #[test]
    fn fit_scales_small_mips_up_to_fill_viewport() {
        // 320px-high preview viewport, wide detail pane:
        // deep mips of a 1024 texture fill the height
        // instead of stopping at the old 4x cap.
        assert_eq!(fit((800.0, 320.0), (64.0, 64.0)), 5.0);
        assert_eq!(fit((800.0, 320.0), (32.0, 32.0)), 10.0);
        assert_eq!(fit((800.0, 320.0), (16.0, 16.0)), 20.0);
        assert_eq!(fit((800.0, 320.0), (4.0, 4.0)), 80.0);
        assert_eq!(fit((800.0, 320.0), (1.0, 1.0)), 320.0);
        // Width-limited small mip fills the width.
        assert_eq!(fit((300.0, 320.0), (30.0, 10.0)), 10.0);
    }

    #[test]
    fn fit_snaps_to_integer_only_when_it_still_fills() {
        // 320/60 = 5.33: integer 5 fills 94% as much, snap.
        assert_eq!(fit((800.0, 320.0), (60.0, 60.0)), 5.0);
        // 320/128 = 2.5: integer 2 would fill only 80%,
        // keep the exact fill scale.
        assert_eq!(fit((800.0, 320.0), (128.0, 128.0)), 2.5);
        // Below 2x there is no integer to snap to but 1x,
        // which would not fill: exact scale.
        assert_eq!(fit((800.0, 320.0), (256.0, 256.0)), 1.25);
    }

    #[test]
    fn fit_shrinks_large_textures_and_guards_degenerate() {
        assert_eq!(fit((800.0, 320.0), (1024.0, 1024.0)), 0.3125);
        assert_eq!(fit((800.0, 320.0), (2048.0, 512.0)), 0.390_625);
        assert_eq!(fit((0.0, 320.0), (32.0, 32.0)), 1.0);
        assert_eq!(fit((800.0, 320.0), (0.0, 32.0)), 1.0);
    }
}
