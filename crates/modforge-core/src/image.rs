//! Texture import profiles and KCD converter prefs.

use crate::error::Result;
use crate::props::Properties;
use crate::tex::codec::{decode_dds, encode_dds, encode_dds_srgb, Target};
use std::fmt::Write as _;
use std::path::Path;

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
    /// (profile, display name, target, sRGB, filename suffixes) in
    /// suffix-detection order (first match wins).
    #[rustfmt::skip]
    const TABLE: &[(Self, &str, Target, bool, &[&str])] = &[
        (Self::Diffuse, "Diffuse", Target::Bc7, true, &["_dif", "_d", "_diffuse", "_albedo", "_color", "_colour"]),
        (Self::Normal, "Normal", Target::Bc5, false, &["_ddna", "_ddn", "_nrm", "_n", "_normal", "_nor"]),
        (Self::Specular, "Specular", Target::Bc5, false, &["_spec", "_s", "_specular", "_rough", "_roughness"]),
        (Self::Gloss, "Gloss", Target::Bc3, false, &["_gloss", "_g"]),
        (Self::AmbientOcclusion, "Ambient Occlusion", Target::Bc1, false, &["_ao", "_ambientocclusion", "_occlusion"]),
        (Self::Emissive, "Emissive", Target::Bc1, true, &["_emissive", "_e", "_emit"]),
        (Self::Mask, "Mask", Target::Bc3, false, &["_mask", "_msk", "_m"]),
        (Self::Id, "ID", Target::Rgba8, false, &["_id"]),
        (Self::Unknown, "Unknown", Target::Bc7, true, &[]),
    ];

    /// TABLE rows are in enum order.
    const fn row(self) -> &'static (Self, &'static str, Target, bool, &'static [&'static str]) {
        &Self::TABLE[self as usize]
    }
    #[must_use]
    pub const fn display_name(&self) -> &'static str {
        self.row().1
    }
    #[must_use]
    pub const fn target(&self) -> Target {
        self.row().2
    }
    /// Colour data the game samples as sRGB.
    #[must_use]
    pub const fn is_srgb(&self) -> bool {
        self.row().3
    }
    #[must_use]
    pub const fn target_name(&self) -> &'static str {
        Self::target_label(self.target())
    }
    /// Label for an actual encode target (the import path
    /// can fall back to RGBA8 for tiny textures, and the
    /// summary must name what was written, not the profile).
    #[must_use]
    pub const fn target_label(target: Target) -> &'static str {
        match target {
            Target::Bc1 => "BC1",
            Target::Bc3 => "BC3",
            Target::Bc5 => "BC5",
            Target::Bc7 => "BC7",
            Target::Rgba8 => "RGBA8",
            Target::Bc4 => "BC4",
        }
    }
    /// Suffix detection by filename suffix, first table match wins.
    #[must_use]
    pub fn detect(file_name: &str) -> FormatProfile {
        // Suffixes are ASCII: compare case-insensitively in
        // place instead of lowercasing a copy of the stem.
        let stem = crate::util::stem_of(file_name);
        Self::TABLE
            .iter()
            .find(|row| {
                row.4
                    .iter()
                    .any(|suffix| crate::util::ends_with_ignore_case(stem, suffix))
            })
            .map_or(FormatProfile::Unknown, |row| row.0)
    }
}

/// How the import profile was chosen. `Undetected` (auto-detect
/// found no suffix) is distinct from a manual Unknown pick: the
/// summary calls only the latter "manual".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProfileSelection {
    AutoDetected(FormatProfile),
    Manual(FormatProfile),
    #[default]
    Undetected,
}

impl ProfileSelection {
    #[must_use]
    pub const fn profile(self) -> FormatProfile {
        match self {
            ProfileSelection::AutoDetected(p) | ProfileSelection::Manual(p) => p,
            ProfileSelection::Undetected => FormatProfile::Unknown,
        }
    }
}

/// Conversion outcome: the DDS bytes exist exactly when conversion
/// succeeded, and the action hint exactly when it did not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextureImportOutcome {
    Converted {
        dds: Vec<u8>,
        output_format: &'static str,
    },
    Failed {
        action_required: &'static str,
    },
}

#[derive(Debug, Clone)]
pub struct TextureImportResult {
    pub warnings: Vec<String>,
    pub detected_source_format: String,
    pub source_width: u32,
    pub source_height: u32,
    pub profile: ProfileSelection,
    pub outcome: TextureImportOutcome,
}

impl Default for TextureImportResult {
    fn default() -> Self {
        TextureImportResult {
            warnings: Vec::new(),
            detected_source_format: String::new(),
            source_width: 0,
            source_height: 0,
            profile: ProfileSelection::Undetected,
            outcome: TextureImportOutcome::Failed {
                action_required: "select a readable texture file",
            },
        }
    }
}

impl TextureImportResult {
    /// The converted DDS, when conversion succeeded.
    #[must_use]
    pub fn converted_dds(&self) -> Option<&[u8]> {
        match &self.outcome {
            TextureImportOutcome::Converted { dds, .. } => Some(dds),
            TextureImportOutcome::Failed { .. } => None,
        }
    }
}

impl TextureImportResult {
    #[must_use]
    pub fn summary(&self) -> String {
        let mut out = format!(
            "Source: {} ({}×{})\nProfile: {} [{}]\n",
            self.detected_source_format,
            self.source_width,
            self.source_height,
            self.profile.profile().display_name(),
            match self.profile {
                ProfileSelection::AutoDetected(_) => "auto",
                ProfileSelection::Manual(_) => "manual",
                // Distinct from a manual Unknown pick, as
                // ProfileSelection documents.
                ProfileSelection::Undetected => "auto, undetected",
            }
        );
        if let TextureImportOutcome::Converted { dds, output_format } = &self.outcome {
            let _ = writeln!(out, "Output: {output_format} — {} bytes", dds.len());
        }
        if !self.warnings.is_empty() {
            out.push_str("Warnings:\n");
            for w in &self.warnings {
                let _ = writeln!(out, "  ⚠ {w}");
            }
        }
        if let TextureImportOutcome::Failed { action_required } = &self.outcome {
            let _ = writeln!(out, "Action needed: {action_required}");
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
        detected_source_format: "Unknown".to_owned(),
        ..Default::default()
    };
    let decoded = if bytes.starts_with(b"DDS ") {
        decode_dds(bytes)
            .map(|r| (r.width, r.height, r.pixels, "DDS".to_owned()))
            .map_err(|e| format!("Cannot read DDS: {e}"))
    } else {
        image::load_from_memory(bytes)
            .map(|img| {
                // to_rgba8() copies even when already RGBA8
                let rgba = match img {
                    image::DynamicImage::ImageRgba8(buf) => buf,
                    img => img.to_rgba8(),
                };
                let (w, h) = rgba.dimensions();
                let format = image::guess_format(bytes)
                    .map_or_else(|_| "Raster".into(), |f| format!("{f:?}"));
                (w, h, rgba.into_raw(), format)
            })
            .map_err(|e| format!("Cannot read image: {e}"))
    };
    let (width, height, pixels, format) = match decoded {
        Ok(d) => d,
        Err(e) => {
            result.warnings.push(e);
            return result;
        }
    };
    result.detected_source_format = format;
    result.source_width = width;
    result.source_height = height;
    let detected = FormatProfile::detect(file_name);
    result.profile = match manual_profile {
        Some(p) => ProfileSelection::Manual(p),
        None if detected != FormatProfile::Unknown => ProfileSelection::AutoDetected(detected),
        None => ProfileSelection::Undetected,
    };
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
    let profile = result.profile.profile();
    let target = if width < 4 {
        Target::Rgba8
    } else {
        profile.target()
    };
    let encoded = if profile.is_srgb() {
        encode_dds_srgb(&pixels, width, height, target, true)
    } else {
        encode_dds(&pixels, width, height, target, true)
    };
    match encoded {
        Ok(dds) => {
            result.outcome = TextureImportOutcome::Converted {
                dds,
                output_format: FormatProfile::target_label(target),
            };
        }
        Err(e) => {
            result.warnings.push(format!("DDS encode failed: {e}"));
            result.outcome = TextureImportOutcome::Failed {
                action_required: "try a different profile",
            };
        }
    }
    result
}

// ── KCD converter prefs ───────────────────────────────────────────────────

/// Converter direction. Serialized as the legacy `importer` bool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KcdDirection {
    /// Split DDS -> TIFF/PNG.
    #[default]
    Exporter,
    /// TIFF/PNG -> split DDS.
    Importer,
}

/// Raster format for export output / import input. Serialized as
/// the legacy `png` bool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KcdRasterFormat {
    #[default]
    Tiff,
    Png,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KcdPrefs {
    pub input: String,
    pub output: String,
    pub save_raw: bool,
    pub separate_gloss: bool,
    pub delete_source: bool,
    pub recursive: bool,
    pub remember_paths: bool,
    pub direction: KcdDirection,
    pub format: KcdRasterFormat,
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
            direction: KcdDirection::Exporter,
            format: KcdRasterFormat::Tiff,
        }
    }
}

impl KcdPrefs {
    const BOOL_KEYS: [&'static str; 5] = [
        "saveRaw",
        "separateGloss",
        "deleteSource",
        "recursive",
        "rememberPaths",
    ];
    const fn bool_fields(&mut self) -> [&mut bool; 5] {
        [
            &mut self.save_raw,
            &mut self.separate_gloss,
            &mut self.delete_source,
            &mut self.recursive,
            &mut self.remember_paths,
        ]
    }
    #[must_use]
    pub fn load(path: &Path) -> KcdPrefs {
        let props = Properties::load(path);
        let mut prefs = KcdPrefs::default();
        for (key, slot) in KcdPrefs::BOOL_KEYS.into_iter().zip(prefs.bool_fields()) {
            if let Some(v) = props.get(key) {
                *slot = v.eq_ignore_ascii_case("true");
            }
        }
        if props
            .get("importer")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        {
            prefs.direction = KcdDirection::Importer;
        }
        if props
            .get("png")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        {
            prefs.format = KcdRasterFormat::Png;
        }
        if prefs.remember_paths {
            props
                .get("input")
                .unwrap_or("")
                .clone_into(&mut prefs.input);
            props
                .get("output")
                .unwrap_or("")
                .clone_into(&mut prefs.output);
        }
        prefs
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut props = Properties::default();
        if self.remember_paths {
            props.set("input", self.input.clone());
            props.set("output", self.output.clone());
        }
        let values = [
            self.save_raw,
            self.separate_gloss,
            self.delete_source,
            self.recursive,
            self.remember_paths,
        ];
        for (key, value) in Self::BOOL_KEYS.into_iter().zip(values) {
            props.set(key, value.to_string());
        }
        props.set(
            "importer",
            (self.direction == KcdDirection::Importer).to_string(),
        );
        props.set("png", (self.format == KcdRasterFormat::Png).to_string());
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
        assert!(
            matches!(result.outcome, TextureImportOutcome::Converted { .. }),
            "{}",
            result.summary()
        );
        assert!(result.converted_dds().unwrap().starts_with(b"DDS "));
        assert!(matches!(
            result.outcome,
            TextureImportOutcome::Converted {
                output_format: "BC7",
                ..
            }
        ));
        // diffuse imports are sRGB-tagged like the game's own textures
        let dds = rusty_dds::Dds::read_limited(
            result.converted_dds().unwrap(),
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
        // Undetected is not "manual"; a tiny texture's
        // RGBA8 fallback is named as written.
        let plain = import_texture("whatever.png", &png, None);
        assert!(
            plain.summary().contains("[auto, undetected]"),
            "{}",
            plain.summary()
        );
        let tiny_img = image::RgbaImage::from_pixel(2, 8, image::Rgba([0, 255, 0, 255]));
        let mut tiny_png = Vec::new();
        tiny_img
            .write_to(
                &mut std::io::Cursor::new(&mut tiny_png),
                image::ImageFormat::Png,
            )
            .unwrap();
        let tiny = import_texture("rock_dif.png", &tiny_png, None);
        assert!(
            tiny.summary().contains("Output: RGBA8"),
            "{}",
            tiny.summary()
        );
        let bad = import_texture("rock_dif.png", b"garbage", None);
        assert!(matches!(bad.outcome, TextureImportOutcome::Failed { .. }));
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
