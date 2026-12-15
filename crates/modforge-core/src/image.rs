//! Texture import profiles and KCD converter prefs.
//! Ported from `com.nukuhack.image/*`.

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
    /// suffix-detection order (the Java order).
    const TABLE: &[(Self, &str, Target, bool, &[&str])] = &[
        (
            Self::Diffuse,
            "Diffuse",
            Target::Bc7,
            true,
            &["_dif", "_d", "_diffuse", "_albedo", "_color", "_colour"],
        ),
        (
            Self::Normal,
            "Normal",
            Target::Bc5,
            false,
            &["_ddna", "_ddn", "_nrm", "_n", "_normal", "_nor"],
        ),
        (
            Self::Specular,
            "Specular",
            Target::Bc5,
            false,
            &["_spec", "_s", "_specular", "_rough", "_roughness"],
        ),
        (Self::Gloss, "Gloss", Target::Bc3, false, &["_gloss", "_g"]),
        (
            Self::AmbientOcclusion,
            "Ambient Occlusion",
            Target::Bc1,
            false,
            &["_ao", "_ambientocclusion", "_occlusion"],
        ),
        (
            Self::Emissive,
            "Emissive",
            Target::Bc1,
            true,
            &["_emissive", "_e", "_emit"],
        ),
        (
            Self::Mask,
            "Mask",
            Target::Bc3,
            false,
            &["_mask", "_msk", "_m"],
        ),
        (Self::Id, "ID", Target::Rgba8, false, &["_id"]),
        (Self::Unknown, "Unknown", Target::Bc7, true, &[]),
    ];

    const fn row(self) -> &'static (Self, &'static str, Target, bool, &'static [&'static str]) {
        let mut i = 0;
        while i < Self::TABLE.len() {
            if Self::TABLE[i].0 as u8 == self as u8 {
                return &Self::TABLE[i];
            }
            i += 1;
        }
        &Self::TABLE[Self::TABLE.len() - 1]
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
        Self::TABLE
            .iter()
            .find(|row| row.4.iter().any(|suffix| stem.ends_with(suffix)))
            .map_or(FormatProfile::Unknown, |row| row.0)
    }
}

#[derive(Debug, Clone, Default)]
pub struct TextureImportResult {
    pub warnings: Vec<String>,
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
    const fn bool_fields(&mut self) -> [(&'static str, &mut bool); 7] {
        [
            ("saveRaw", &mut self.save_raw),
            ("separateGloss", &mut self.separate_gloss),
            ("deleteSource", &mut self.delete_source),
            ("recursive", &mut self.recursive),
            ("rememberPaths", &mut self.remember_paths),
            ("importer", &mut self.importer),
            ("png", &mut self.png),
        ]
    }
    #[must_use]
    pub fn load(path: &Path) -> KcdPrefs {
        let props = Properties::load(path);
        let mut prefs = KcdPrefs::default();
        for (key, slot) in prefs.bool_fields() {
            if let Some(v) = props.get(key) {
                *slot = v.eq_ignore_ascii_case("true");
            }
        }
        if prefs.remember_paths {
            prefs.input = props.get("input").unwrap_or("").to_owned();
            prefs.output = props.get("output").unwrap_or("").to_owned();
        }
        prefs
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut props = Properties::default();
        if self.remember_paths {
            props.set("input", self.input.clone());
            props.set("output", self.output.clone());
        }
        for (key, value) in [
            ("saveRaw", self.save_raw),
            ("separateGloss", self.separate_gloss),
            ("deleteSource", self.delete_source),
            ("recursive", self.recursive),
            ("rememberPaths", self.remember_paths),
            ("importer", self.importer),
            ("png", self.png),
        ] {
            props.set(key, value.to_string());
        }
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
