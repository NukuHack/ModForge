//! Texture import profiles, DDS<->PNG conversion, KCD converter prefs.
//! Ported from `com.nukuhack.image/*` + `IconService.convertImages`.

use crate::error::{Error, Result};
use crate::pak::{collect_files, is_zip_like, read_entries, safe_join};
use crate::props::Properties;
use crate::tex::codec::{decode_dds, decode_dds_file, encode_dds, encode_dds_srgb, Target};
use crate::util::random_string;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FormatProfile {
    Diffuse,
    Normal,
    Specular,
    Gloss,
    AmbientOcclusion,
    Emissive,
    Mask,
    Id,
    #[default]
    Unknown,
}

impl FormatProfile {
    #[must_use]
    pub const fn display_name(&self) -> &'static str {
        match self {
            FormatProfile::Diffuse => "Diffuse",
            FormatProfile::Normal => "Normal",
            FormatProfile::Specular => "Specular",
            FormatProfile::Gloss => "Gloss",
            FormatProfile::AmbientOcclusion => "Ambient Occlusion",
            FormatProfile::Emissive => "Emissive",
            FormatProfile::Mask => "Mask",
            FormatProfile::Id => "ID",
            FormatProfile::Unknown => "Unknown",
        }
    }
    #[must_use]
    pub const fn target(&self) -> Target {
        match self {
            FormatProfile::Diffuse | FormatProfile::Unknown => Target::Bc7,
            FormatProfile::Gloss | FormatProfile::Mask => Target::Bc3,
            FormatProfile::Normal | FormatProfile::Specular => Target::Bc5,
            FormatProfile::AmbientOcclusion | FormatProfile::Emissive => Target::Bc1,
            FormatProfile::Id => Target::Rgba8,
        }
    }
    /// Colour data the game samples as sRGB.
    #[must_use]
    pub const fn is_srgb(&self) -> bool {
        matches!(
            self,
            FormatProfile::Diffuse | FormatProfile::Emissive | FormatProfile::Unknown
        )
    }
    #[must_use]
    pub const fn target_name(&self) -> &'static str {
        match self.target() {
            Target::Bc1 => "BC1",
            Target::Bc3 => "BC3",
            Target::Bc5 => "BC5",
            Target::Bc7 => "BC7",
            Target::Rgba8 => "RGBA8",
            Target::Bc4 => "BC4",
        }
    }
    /// Suffix detection, in the Java order.
    #[must_use]
    pub fn detect(file_name: &str) -> FormatProfile {
        let stem = crate::util::stem_of(file_name).to_lowercase();
        let has = |suffixes: &[&str]| suffixes.iter().any(|s| stem.ends_with(s));
        if has(&["_dif", "_d", "_diffuse", "_albedo", "_color", "_colour"]) {
            FormatProfile::Diffuse
        } else if has(&["_ddna", "_ddn", "_nrm", "_n", "_normal", "_nor"]) {
            FormatProfile::Normal
        } else if has(&["_spec", "_s", "_specular", "_rough", "_roughness"]) {
            FormatProfile::Specular
        } else if has(&["_gloss", "_g"]) {
            FormatProfile::Gloss
        } else if has(&["_ao", "_ambientocclusion", "_occlusion"]) {
            FormatProfile::AmbientOcclusion
        } else if has(&["_emissive", "_e", "_emit"]) {
            FormatProfile::Emissive
        } else if has(&["_mask", "_msk", "_m"]) {
            FormatProfile::Mask
        } else if has(&["_id"]) {
            FormatProfile::Id
        } else {
            FormatProfile::Unknown
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TextureImportResult {
    pub messages: Vec<String>,
    pub warnings: Vec<String>,
    pub source_file_name: String,
    pub detected_source_format: String,
    pub source_width: u32,
    pub source_height: u32,
    pub profile: FormatProfile,
    pub profile_auto_detected: bool,
    pub conversion_succeeded: bool,
    pub converted_dds: Option<Vec<u8>>,
    pub output_format_description: String,
    pub action_required: Option<String>,
}

impl TextureImportResult {
    #[must_use]
    pub fn summary(&self) -> String {
        let mut out = format!(
            "Source: {} ({}×{})\nProfile: {} [{}]\n",
            self.detected_source_format,
            self.source_width,
            self.source_height,
            self.profile.display_name(),
            if self.profile_auto_detected {
                "auto"
            } else {
                "manual"
            }
        );
        if self.conversion_succeeded {
            let _ = writeln!(
                out,
                "Output: {} — {}",
                self.output_format_description,
                self.converted_dds
                    .as_ref()
                    .map_or_else(|| "n/a".into(), |b| format!("{} bytes", b.len()))
            );
        }
        if !self.warnings.is_empty() {
            out.push_str("Warnings:\n");
            for w in &self.warnings {
                let _ = writeln!(out, "  ⚠ {w}");
            }
        }
        if let Some(action) = &self.action_required {
            let _ = writeln!(out, "Action needed: {action}");
        }
        out.trim().to_owned()
    }
}

/// Import any supported image (DDS or raster) and re-encode as KCD DDS with
/// a full mip chain. Unreadable input -> failed result, not an error.
#[must_use]
pub fn import_texture(
    file_name: &str,
    bytes: &[u8],
    manual_profile: Option<FormatProfile>,
) -> TextureImportResult {
    let mut result = TextureImportResult {
        source_file_name: file_name.to_owned(),
        detected_source_format: "Unknown".to_owned(),
        ..Default::default()
    };
    let (width, height, pixels, format) = if bytes.starts_with(b"DDS ") {
        match decode_dds(bytes) {
            Ok(rgba) => (rgba.width, rgba.height, rgba.pixels, "DDS".to_owned()),
            Err(e) => {
                result.warnings.push(format!("Cannot read DDS: {e}"));
                result.action_required = Some("select a readable texture file".into());
                return result;
            }
        }
    } else {
        match image::load_from_memory(bytes) {
            Ok(img) => {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let format = image::guess_format(bytes)
                    .map_or_else(|_| "Raster".into(), |f| format!("{f:?}"));
                (w, h, rgba.into_raw(), format)
            }
            Err(e) => {
                result.warnings.push(format!("Cannot read image: {e}"));
                result.action_required = Some("select a readable texture file".into());
                return result;
            }
        }
    };
    result.detected_source_format = format;
    result.source_width = width;
    result.source_height = height;
    let detected = FormatProfile::detect(file_name);
    result.profile = manual_profile.unwrap_or(detected);
    result.profile_auto_detected = manual_profile.is_none() && detected != FormatProfile::Unknown;
    if !width.is_power_of_two() || !height.is_power_of_two() {
        result.warnings.push(format!(
            "Dimensions {width}×{height} are not power-of-two; the game may reject this texture."
        ));
    }
    if width < 4 || height < 4 {
        result
            .warnings
            .push("Texture is smaller than 4×4; block compression needs at least 4×4.".into());
    }
    if width > 8192 || height > 8192 {
        result
            .warnings
            .push(format!("Texture is very large ({width}×{height})."));
    }
    let target = if width < 4 {
        Target::Rgba8
    } else {
        result.profile.target()
    };
    let encoded = if result.profile.is_srgb() {
        encode_dds_srgb(&pixels, width, height, target, true)
    } else {
        encode_dds(&pixels, width, height, target, true)
    };
    match encoded {
        Ok(dds) => {
            result.conversion_succeeded = true;
            result.output_format_description = result.profile.target_name().to_owned();
            result.converted_dds = Some(dds);
        }
        Err(e) => {
            result.warnings.push(format!("DDS encode failed: {e}"));
            result.action_required = Some("try a different profile".into());
        }
    }
    result
}

// ── DDS <-> PNG batch conversion (Archive/Image pages) ────────────────────

fn backup_if_exists(path: &Path) {
    if !path.exists() {
        return;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let backup_dir = parent.join("image_backup");
    let _ = std::fs::create_dir_all(&backup_dir);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dest = backup_dir.join(format!("{stem}_{}.{ext}", random_string(8)));
    let _ = std::fs::rename(path, dest)
        .or_else(|_| std::fs::copy(path, backup_dir.join("backup")).map(|_| ()));
}

fn convert_single(src: &Path, output_dir: &Path, to_png: bool) -> Result<PathBuf> {
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bytes = std::fs::read(src)?;
    if to_png {
        // assemble KCD split sets instead of failing on the base file alone
        let rgba = decode_dds_file(src)?;
        let out = output_dir.join(format!("{stem}.png"));
        backup_if_exists(&out);
        let img = image::RgbaImage::from_raw(rgba.width, rgba.height, rgba.pixels)
            .ok_or_else(|| Error::msg("decoded DDS has inconsistent size"))?;
        img.save(&out)?;
        Ok(out)
    } else {
        let img = image::load_from_memory(&bytes)?.to_rgba8();
        let (w, h) = img.dimensions();
        let dds = encode_dds_srgb(&img.into_raw(), w, h, Target::Bc7, true)?;
        let out = output_dir.join(format!("{stem}.dds"));
        backup_if_exists(&out);
        std::fs::write(&out, dds)?;
        Ok(out)
    }
}

/// Convert a file, a folder (recursive, in place), or a zip/pak archive
/// (into `<stem>_converted/` mirroring entry paths).
pub fn convert_images(input: &Path, to_png: bool) -> Result<Vec<PathBuf>> {
    let mut outputs = Vec::new();
    if input.is_dir() {
        let mut files = Vec::new();
        collect_files(input, input, &mut files)?;
        for file in files {
            let ext = file
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if (to_png && ext == "dds") || (!to_png && ext == "png") {
                if let Some(parent) = file.parent() {
                    {
                        let out = convert_single(&file, parent, to_png)?;
                        outputs.push(out);
                    }
                }
            }
        }
    } else if is_zip_like(input) {
        let stem = input
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let base = input
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(format!("{stem}_converted"));
        for entry in read_entries(input)? {
            let ext = Path::new(&entry.name)
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !((to_png && ext == "dds") || (!to_png && ext == "png")) {
                continue;
            }
            // Java had no zip-slip check here; fixed.
            let Some(target) = safe_join(&base, &entry.name) else {
                continue;
            };
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
                std::fs::write(&target, &entry.data)?;
                outputs.push(convert_single(&target, parent, to_png)?);
            }
        }
    } else if input.is_file() {
        let parent = input.parent().unwrap_or_else(|| Path::new("."));
        outputs.push(convert_single(input, parent, to_png)?);
    }
    Ok(outputs)
}

// ── KCD converter prefs ───────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KcdPrefs {
    pub input: String,
    pub output: String,
    pub save_raw: bool,
    pub separate_gloss: bool,
    pub delete_source: bool,
    pub recursive: bool,
    pub remember_paths: bool,
    /// Texture Importer mode (image -> split DDS) instead of Exporter.
    pub importer: bool,
    /// PNG instead of TIFF (export output / import input).
    pub png: bool,
}

impl Default for KcdPrefs {
    fn default() -> Self {
        KcdPrefs {
            input: String::new(),
            output: String::new(),
            save_raw: false,
            separate_gloss: false,
            delete_source: false,
            recursive: false,
            remember_paths: true,
            importer: false,
            png: false,
        }
    }
}

impl KcdPrefs {
    #[must_use]
    pub fn load(path: &Path) -> KcdPrefs {
        let props = Properties::load(path);
        let mut prefs = KcdPrefs::default();
        let get_bool = |key: &str, default: bool| {
            props
                .get(key)
                .map_or(default, |v| v.eq_ignore_ascii_case("true"))
        };
        prefs.remember_paths = get_bool("rememberPaths", true);
        if prefs.remember_paths {
            prefs.input = props.get("input").unwrap_or("").to_owned();
            prefs.output = props.get("output").unwrap_or("").to_owned();
        }
        prefs.save_raw = get_bool("saveRaw", false);
        prefs.separate_gloss = get_bool("separateGloss", false);
        prefs.delete_source = get_bool("deleteSource", false);
        prefs.recursive = get_bool("recursive", false);
        prefs.importer = get_bool("importer", false);
        prefs.png = get_bool("png", false);
        prefs
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut props = Properties::default();
        if self.remember_paths {
            props.set("input", self.input.clone());
            props.set("output", self.output.clone());
        }
        props.set("saveRaw", self.save_raw.to_string());
        props.set("separateGloss", self.separate_gloss.to_string());
        props.set("deleteSource", self.delete_source.to_string());
        props.set("recursive", self.recursive.to_string());
        props.set("rememberPaths", self.remember_paths.to_string());
        props.set("importer", self.importer.to_string());
        props.set("png", self.png.to_string());
        props.save_atomic(path, "ModForge KCD converter")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles() {
        assert_eq!(
            FormatProfile::detect("rock_dif.dds"),
            FormatProfile::Diffuse
        );
        assert_eq!(FormatProfile::detect("rock_NRM.png"), FormatProfile::Normal);
        assert_eq!(FormatProfile::detect("thing_id.png"), FormatProfile::Id);
        assert_eq!(
            FormatProfile::detect("whatever.png"),
            FormatProfile::Unknown
        );
        assert_eq!(FormatProfile::detect("x.png"), FormatProfile::Unknown);
    }

    #[test]
    fn import_png_and_garbage() {
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]));
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let result = import_texture("rock_dif.png", &png, None);
        assert!(result.conversion_succeeded, "{}", result.summary());
        assert!(result.converted_dds.as_ref().unwrap().starts_with(b"DDS "));
        assert_eq!(result.output_format_description, "BC7");
        // diffuse imports are sRGB-tagged like the game's own textures
        let dds = rusty_dds::Dds::read_limited(
            result.converted_dds.as_ref().unwrap().as_slice(),
            crate::tex::codec::MAX_DDS_BYTES,
        )
        .unwrap();
        assert_eq!(
            dds.get_dxgi_format(),
            Some(rusty_dds::DxgiFormat::BC7_UNorm_sRGB)
        );
        assert_eq!(
            FormatProfile::detect("rock_ddna.png"),
            FormatProfile::Normal
        );
        let bad = import_texture("rock_dif.png", b"garbage", None);
        assert!(!bad.conversion_succeeded);
        assert!(bad.action_required.is_some());
    }

    #[test]
    fn kcd_prefs_round_trip() {
        let dir = std::env::temp_dir().join(format!("modforge-kcdprefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kcd-converter.properties");
        let prefs = KcdPrefs {
            input: "/in".into(),
            output: "/out".into(),
            save_raw: true,
            remember_paths: false,
            ..Default::default()
        };
        prefs.save(&path).unwrap();
        let back = KcdPrefs::load(&path);
        assert_eq!(back.input, ""); // rememberPaths=false drops paths
        assert!(back.save_raw);
        assert!(!back.remember_paths);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
