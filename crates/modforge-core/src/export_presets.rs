//! Named export presets for headless `--export-preset`:
//! a preset is one mod plus the two explicit allowances the
//! GUI asks about (incomplete load, game running), stored
//! as `export-presets.json` in the config dir:
//!
//! ```json
//! {"presets": {"release": {"mod": "my_mod",
//!   "allowIncompleteLoad": false, "allowGameRunning": false}}}
//! ```
//!
//! Hand-editing is supported: unknown keys (top-level and
//! per-preset) are preserved verbatim across save/delete,
//! and a malformed file is an error naming the file — never
//! silently treated as "no presets" and overwritten.

use crate::error::{Error, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportPreset {
    pub mod_id: String,
    pub allow_incomplete_load: bool,
    pub allow_game_running: bool,
    /// Unknown per-preset keys, preserved verbatim.
    pub extra: Vec<(String, serde_json::Value)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportPresets {
    /// By name, sorted (deterministic file + listing order).
    pub presets: BTreeMap<String, ExportPreset>,
    /// Unknown top-level keys, preserved verbatim.
    pub extra: Vec<(String, serde_json::Value)>,
}

impl ExportPresets {
    #[must_use]
    pub fn path_in(config_dir: &Path) -> PathBuf {
        config_dir.join("export-presets.json")
    }

    /// Load from the config dir; a missing file is an empty
    /// set, a malformed one is an error (see module docs).
    pub fn load(config_dir: &Path) -> Result<Self> {
        let path = Self::path_in(config_dir);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => {
                return Err(Error::msg(format!(
                    "cannot read export presets {}: {e}",
                    path.display()
                )));
            }
        };
        Self::parse(&text).map_err(|e| {
            Error::msg(format!(
                "export presets {} are malformed: {e} — fix or delete the file; nothing was overwritten",
                path.display()
            ))
        })
    }

    fn parse(text: &str) -> std::result::Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let object = value
            .as_object()
            .ok_or_else(|| "top level is not a JSON object".to_owned())?;
        let mut out = Self::default();
        for (key, value) in object {
            if key != "presets" {
                out.extra.push((key.clone(), value.clone()));
                continue;
            }
            let presets = value
                .as_object()
                .ok_or_else(|| "\"presets\" is not a JSON object".to_owned())?;
            for (name, preset) in presets {
                out.presets
                    .insert(name.clone(), parse_preset(name, preset)?);
            }
        }
        Ok(out)
    }

    /// Atomic write (tmp + rename via `write_atomic`), keys
    /// sorted, unknown keys preserved.
    pub fn save(&self, config_dir: &Path) -> Result<()> {
        let presets: serde_json::Map<String, serde_json::Value> = self
            .presets
            .iter()
            .map(|(name, preset)| {
                let mut object = serde_json::Map::new();
                object.insert("mod".into(), preset.mod_id.clone().into());
                object.insert(
                    "allowIncompleteLoad".into(),
                    preset.allow_incomplete_load.into(),
                );
                object.insert("allowGameRunning".into(), preset.allow_game_running.into());
                for (key, value) in &preset.extra {
                    object.insert(key.clone(), value.clone());
                }
                (name.clone(), serde_json::Value::Object(object))
            })
            .collect();
        let mut root = serde_json::Map::new();
        root.insert("presets".into(), serde_json::Value::Object(presets));
        for (key, value) in &self.extra {
            root.insert(key.clone(), value.clone());
        }
        let text = serde_json::to_string_pretty(&serde_json::Value::Object(root))
            .expect("preset JSON is always serializable");
        crate::util::write_atomic(&Self::path_in(config_dir), format!("{text}\n").as_bytes())
    }
}

fn parse_preset(
    name: &str,
    value: &serde_json::Value,
) -> std::result::Result<ExportPreset, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("preset {name:?} is not a JSON object"))?;
    let mut preset = ExportPreset::default();
    for (key, value) in object {
        match key.as_str() {
            "mod" => {
                value
                    .as_str()
                    .ok_or_else(|| format!("preset {name:?}: \"mod\" is not a string"))?
                    .clone_into(&mut preset.mod_id);
            }
            "allowIncompleteLoad" => {
                preset.allow_incomplete_load = value.as_bool().ok_or_else(|| {
                    format!("preset {name:?}: \"allowIncompleteLoad\" is not a boolean")
                })?;
            }
            "allowGameRunning" => {
                preset.allow_game_running = value.as_bool().ok_or_else(|| {
                    format!("preset {name:?}: \"allowGameRunning\" is not a boolean")
                })?;
            }
            _ => preset.extra.push((key.clone(), value.clone())),
        }
    }
    if preset.mod_id.trim().is_empty() {
        return Err(format!("preset {name:?} has no \"mod\""));
    }
    Ok(preset)
}

/// A preset name is a config key, not a path: trimmed,
/// non-empty, no control characters. Anything else goes.
#[must_use]
pub fn preset_name_valid(name: &str) -> bool {
    !name.trim().is_empty() && name == name.trim() && !name.chars().any(char::is_control)
}

#[cfg(test)]
mod tests;
