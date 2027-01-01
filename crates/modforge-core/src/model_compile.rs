//! Model round-trip compile, stage 3 (ROADMAP Tier 3):
//! Blender → KCD2. ModForge generates a Blender add-on /
//! standalone script (installed only by an explicit user
//! action, never silently) that exports static meshes as
//! FBX and rigged meshes as CryEngine-flavoured DAE plus a
//! `modforge-model.json` sidecar manifest (material slots
//! in order, helper-point empties, physics proxies,
//! textures, skeleton/parts). This module then runs the
//! user's official `rc.exe` (detected from the configured
//! path, Steam libraries / official-tools folders, tools
//! folders, then `PATH` — detect-never-redistribute: it is
//! Warhorse's binary and is never bundled or copied) as a
//! bounded subprocess to compile `.cgf` / `.skin`, DDS
//! textures, `.mtl` (material-slot order preserved) and
//! `.cdf`, grafts helper/physics chunks from the base
//! model when that is provable from the chunk data (else a
//! named warning per helper, never a silent drop), and
//! writes the result as loose mod files
//! (`<mod>/Data/Objects/…`) the existing export/pack path
//! ships unchanged.
//!
//! Windows-first: `rc.exe` is a Windows binary. On
//! Linux/macOS a `.exe` rc is only run through an
//! explicitly configured Wine binary, and that path is
//! unproven — the report says so, nothing promises it
//! works. Exact rc flags/output placement are likewise
//! unproven until a real Modding Tools install is
//! exercised (🖥️🎮); the pipeline therefore validates the
//! compiled bytes (CrCh magic + chunk table) and names
//! every missing/unexpected output instead of trusting
//! exit code 0.
//!
//! Only user-configured/discovered rc/Blender/converter
//! binaries are ever executed, always bounded (no shell,
//! timeout, captured output via
//! [`crate::model_export::run_bounded`]).

use crate::error::{Error, Result};
use crate::model_export::{discover_tool, run_bounded, ToolDiscovery, ToolKind};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Helper-point empty name prefixes the add-on preserves
/// and the compiler looks for in the base model: weapon
/// slots / pick-up / placement points and the sharpening
/// centre (ROADMAP stage 3).
pub const HELPER_PREFIXES: &[&str] = &["slt_", "pck_ir_", "plc_", "sharpening_center"];

/// Whether an object/empty name is a KCD2 helper point.
#[must_use]
pub fn is_helper_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    HELPER_PREFIXES.iter().any(|p| lower.starts_with(p))
}

/// Whether an object name marks a physics/shadow proxy
/// (`$physics_proxy` and friends).
#[must_use]
pub fn is_physics_proxy_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("physics_proxy") || lower.starts_with("$physics") || lower == "proxy"
}

/// Static (FBX → `.cgf`) or rigged (DAE → `.skin` + `.cdf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompileKind {
    Static,
    Rigged,
}

impl CompileKind {
    /// Kind from the Blender export's extension.
    #[must_use]
    pub fn from_source(path: &Path) -> Option<Self> {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("fbx") => Some(CompileKind::Static),
            Some("dae") => Some(CompileKind::Rigged),
            _ => None,
        }
    }
    /// Compiled model extension.
    #[must_use]
    pub const fn output_ext(self) -> &'static str {
        match self {
            CompileKind::Static => "cgf",
            CompileKind::Rigged => "skin",
        }
    }
}

/// One material slot, in slot order (index = position).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MaterialSlot {
    pub name: String,
    pub shader: String,
    pub surface_type: String,
    /// (map kind, texture path as authored) pairs.
    pub textures: Vec<(String, String)>,
}

/// One helper-point empty from the Blender scene.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HelperPoint {
    pub name: String,
    pub location: [f64; 3],
    pub rotation_deg: [f64; 3],
}

/// The sidecar manifest the generated Blender add-on /
/// script writes beside the FBX/DAE. Hand-writable too:
/// every field is optional except what the compile needs,
/// unknown fields are ignored (a newer add-on's manifest
/// still compiles), and absent manifest = compile with
/// named warnings for everything it would have carried.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelManifest {
    pub kind: Option<CompileKind>,
    /// Inner path the model ships at (`Objects/…`).
    pub inner_path: Option<String>,
    /// Material slots in compiled order.
    pub materials: Vec<MaterialSlot>,
    pub helpers: Vec<HelperPoint>,
    /// Physics proxy object names in the scene.
    pub physics_proxies: Vec<String>,
    /// Texture source paths (relative to the FBX/DAE
    /// folder) to compile/copy to DDS beside the model.
    pub textures: Vec<String>,
    /// Rigged: skeleton inner path for the `.cdf`.
    pub skeleton: Option<String>,
    /// Rigged: `.cdf` CA_SKIN part inner paths; empty =
    /// the compiled `.skin` alone.
    pub cdf_parts: Vec<String>,
    /// Base model inner path helpers/physics graft from.
    pub base_model: Option<String>,
}

fn str_field(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .filter(|s| !s.trim().is_empty())
}

fn vec3(value: Option<&serde_json::Value>) -> [f64; 3] {
    let mut out = [0.0; 3];
    if let Some(items) = value.and_then(serde_json::Value::as_array) {
        for (slot, item) in out.iter_mut().zip(items) {
            *slot = item.as_f64().unwrap_or(0.0);
        }
    }
    out
}

impl ModelManifest {
    /// Parse sidecar JSON; a malformed manifest is an
    /// error naming the defect, never a silent default.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|e| Error::msg(format!("modforge-model.json does not parse: {e}")))?;
        let kind = match str_field(&value, "kind").as_deref() {
            Some("static") => Some(CompileKind::Static),
            Some("rigged") => Some(CompileKind::Rigged),
            Some(other) => {
                return Err(Error::msg(format!(
                    "modforge-model.json kind '{other}' is not static/rigged"
                )));
            }
            None => None,
        };
        let mut materials = Vec::new();
        for slot in value
            .get("materials")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
        {
            let textures = slot
                .get("textures")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|t| Some((str_field(t, "map")?, str_field(t, "file")?)))
                .collect();
            materials.push(MaterialSlot {
                name: str_field(slot, "name").unwrap_or_default(),
                shader: str_field(slot, "shader").unwrap_or_default(),
                surface_type: str_field(slot, "surfaceType").unwrap_or_default(),
                textures,
            });
        }
        let helpers = value
            .get("helpers")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|h| {
                Some(HelperPoint {
                    name: str_field(h, "name")?,
                    location: vec3(h.get("location")),
                    rotation_deg: vec3(h.get("rotationDeg")),
                })
            })
            .collect();
        let strings = |key: &str| -> Vec<String> {
            value
                .get(key)
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        };
        Ok(ModelManifest {
            kind,
            inner_path: str_field(&value, "innerPath"),
            materials,
            helpers,
            physics_proxies: strings("physicsProxies"),
            textures: strings("textures"),
            skeleton: str_field(&value, "skeleton"),
            cdf_parts: strings("cdfParts"),
            base_model: str_field(&value, "baseModel"),
        })
    }
}

/// Candidate folders an official-tools `rc.exe` may live
/// in, from Steam library roots + the configured game
/// dir: the game folder's tools subfolders and sibling
/// Modding Tools installs under `steamapps/common`.
/// Detection only — nothing here is copied or shipped.
#[must_use]
pub fn rc_candidate_dirs(game_dir: Option<&Path>, libraries: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |dir: PathBuf| {
        if !out.contains(&dir) {
            out.push(dir);
        }
    };
    if let Some(game) = game_dir {
        for rel in ["Tools", "ModdingTools", "tools", "Bin64", ""] {
            push(game.join(rel));
        }
        if let Some(parent) = game.parent() {
            for name in [
                "KCD2 Modding Tools",
                "Kingdom Come Deliverance II Modding Tools",
                "KCD2ModdingTools",
            ] {
                push(parent.join(name));
            }
        }
    }
    for library in libraries {
        let common = library.join("steamapps/common");
        for name in [
            "KCD2 Modding Tools",
            "Kingdom Come Deliverance II Modding Tools",
            "KCD2ModdingTools",
            "KingdomComeDeliverance2/Tools",
            "Kingdom Come Deliverance II/Tools",
        ] {
            push(common.join(name));
        }
    }
    out
}

/// Discover `rc.exe`: configured path first (set-but-
/// missing errors, never falls through), then official-
/// tools candidate dirs, tools folders, then `PATH`.
pub fn discover_rc(
    configured: &str,
    config_dir: &Path,
    game_dir: Option<&Path>,
) -> Result<PathBuf> {
    let mut discovery = ToolDiscovery::for_app(configured, config_dir);
    let libraries = crate::steam::steam_library_roots();
    // Official-tools candidates before generic tools/PATH:
    // a stray rc.exe on PATH is not the KCD2 one.
    let mut dirs = rc_candidate_dirs(game_dir, &libraries);
    dirs.append(&mut discovery.tools_dirs);
    discovery.tools_dirs = dirs;
    discover_tool(ToolKind::Rc, &discovery)
}

/// The generated Blender add-on source. One file serves
/// both shapes: installed as an add-on (explicit install
/// action only) it registers File > Export > KCD2 model;
/// run as a standalone script (`blender --python`) it
/// exports the open scene beside the .blend. Static →
/// FBX, rigged (armature present or forced) → DAE; helper
/// empties (`slt_*`/`pck_ir_*`/`plc_*`/
/// `sharpening_center`), physics proxies, material slots
/// in order, textures and the skeleton reference land in
/// `modforge-model.json` beside the export. Own
/// implementation from the ROADMAP description; no
/// ModMaster/Toolkit code.
#[must_use]
pub const fn blender_addon_source() -> &'static str {
    ADDON_SOURCE
}

const ADDON_SOURCE: &str = r#"# ModForge KCD2 model export add-on (generated by ModForge).
# Install ONLY via ModForge's explicit "Install Blender
# add-on" action or Blender's own add-on preferences --
# ModForge never writes this into Blender silently.
# Static scene -> FBX, rigged (armature) -> DAE, plus a
# modforge-model.json sidecar (material slots in order,
# helper empties, physics proxies, textures) that
# ModForge's compile step feeds to the official rc.exe.
bl_info = {
    "name": "ModForge KCD2 Model Export",
    "author": "ModForge",
    "version": (1, 0, 0),
    "blender": (3, 0, 0),
    "category": "Import-Export",
    "description": "Export static FBX / rigged DAE + modforge-model.json for ModForge rc.exe compile",
}
import json
import os

HELPER_PREFIXES = ("slt_", "pck_ir_", "plc_", "sharpening_center")


def _is_helper(name):
    return name.lower().startswith(HELPER_PREFIXES)


def _is_proxy(name):
    low = name.lower()
    return "physics_proxy" in low or low.startswith("$physics") or low == "proxy"


def collect_manifest(context, rigged):
    materials = []
    seen = []
    for obj in context.scene.objects:
        if obj.type != "MESH":
            continue
        for slot in obj.material_slots:
            mat = slot.material
            if mat is None or mat.name in seen:
                continue
            seen.append(mat.name)
            textures = []
            if mat.use_nodes and mat.node_tree:
                for node in mat.node_tree.nodes:
                    if node.type == "TEX_IMAGE" and node.image:
                        textures.append({
                            "map": "Diffuse",
                            "file": bpy.path.abspath(node.image.filepath),
                        })
            materials.append({
                "name": mat.name,
                "shader": mat.get("modforge_shader", "Illum"),
                "surfaceType": mat.get("modforge_surface_type", ""),
                "textures": textures,
            })
    helpers = []
    proxies = []
    for obj in context.scene.objects:
        if obj.type == "EMPTY" and _is_helper(obj.name):
            helpers.append({
                "name": obj.name,
                "location": list(obj.location),
                "rotationDeg": [__import__("math").degrees(a) for a in obj.rotation_euler],
            })
        elif _is_proxy(obj.name):
            proxies.append(obj.name)
    textures = sorted({t["file"] for m in materials for t in m["textures"]})
    return {
        "kind": "rigged" if rigged else "static",
        "materials": materials,
        "helpers": helpers,
        "physicsProxies": proxies,
        "textures": textures,
        "skeleton": context.scene.get("modforge_skeleton", ""),
        "innerPath": context.scene.get("modforge_inner_path", ""),
        "baseModel": context.scene.get("modforge_base_model", ""),
    }


def export_kcd2(context, filepath):
    rigged = any(o.type == "ARMATURE" for o in context.scene.objects)
    stem, _ext = os.path.splitext(filepath)
    target = stem + (".dae" if rigged else ".fbx")
    if rigged:
        bpy.ops.wm.collada_export(filepath=target)
    else:
        bpy.ops.export_scene.fbx(filepath=target, use_selection=False)
    manifest = collect_manifest(context, rigged)
    sidecar = os.path.join(os.path.dirname(target), "modforge-model.json")
    with open(sidecar, "w", encoding="utf-8") as fh:
        json.dump(manifest, fh, indent=2)
    return target, sidecar


try:
    import bpy
    from bpy.props import StringProperty
    from bpy_extras.io_utils import ExportHelper

    class ExportKCD2(bpy.types.Operator, ExportHelper):
        bl_idname = "export_scene.modforge_kcd2"
        bl_label = "Export KCD2 model (ModForge)"
        filename_ext = ".fbx"
        filepath: StringProperty(subtype="FILE_PATH")

        def execute(self, context):
            target, sidecar = export_kcd2(context, self.filepath)
            self.report({"INFO"}, "Wrote %s + %s" % (target, sidecar))
            return {"FINISHED"}

    def _menu(self, context):
        self.layout.operator(ExportKCD2.bl_idname, text="KCD2 model (ModForge)")

    def register():
        bpy.utils.register_class(ExportKCD2)
        bpy.types.TOPBAR_MT_file_export.append(_menu)

    def unregister():
        bpy.types.TOPBAR_MT_file_export.remove(_menu)
        bpy.utils.unregister_class(ExportKCD2)

    if __name__ == "__main__":
        # Standalone script run: export beside the .blend.
        blend = bpy.data.filepath
        out = os.path.splitext(blend)[0] if blend else os.path.join(os.getcwd(), "model")
        print(export_kcd2(bpy.context, out))
except ImportError:
    pass
"#;

/// Where an explicit add-on install landed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddonInstall {
    pub path: PathBuf,
    /// True when an identical add-on was already there.
    pub already_current: bool,
}

/// Install the generated add-on into `addons_dir` (a
/// Blender `scripts/addons` folder the caller picked or
/// detected). This is the explicit install action: it is
/// only ever called from a user click/CLI flag, never as
/// a side effect of export/compile. A differing existing
/// file is refused unless `overwrite` (the GUI confirm),
/// so a hand-edited add-on is never silently replaced.
pub fn install_blender_addon(addons_dir: &Path, overwrite: bool) -> Result<AddonInstall> {
    let path = addons_dir.join("modforge_kcd2_export.py");
    if let Ok(existing) = std::fs::read_to_string(&path) {
        if existing == ADDON_SOURCE {
            return Ok(AddonInstall {
                path,
                already_current: true,
            });
        }
        if !overwrite {
            return Err(Error::msg(format!(
                "{} already exists and differs from the generated add-on; \
                 confirm overwrite to replace it",
                path.display()
            )));
        }
    }
    std::fs::create_dir_all(addons_dir)
        .map_err(|e| Error::msg(format!("could not create {}: {e}", addons_dir.display())))?;
    crate::util::write_atomic(&path, ADDON_SOURCE.as_bytes())?;
    Ok(AddonInstall {
        path,
        already_current: false,
    })
}

/// Detected Blender add-on folders (`scripts/addons`
/// under each versioned config dir), newest version
/// first. Detection only; installing stays explicit.
#[must_use]
pub fn blender_addons_dirs() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        roots.push(home.join(".config/blender"));
        roots.push(home.join("Library/Application Support/Blender"));
        roots.push(home.join("snap/blender/common/.config/blender"));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        roots.push(PathBuf::from(appdata).join("Blender Foundation/Blender"));
    }
    let mut out = Vec::new();
    for root in roots {
        let mut versions: Vec<PathBuf> = std::fs::read_dir(&root)
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.is_dir())
                    .collect()
            })
            .unwrap_or_default();
        versions.sort();
        versions.reverse();
        for version in versions {
            let addons = version.join("scripts/addons");
            if version.join("scripts").is_dir() || addons.is_dir() {
                out.push(addons);
            }
        }
    }
    out
}

/// Options for one compile.
#[derive(Debug, Clone)]
pub struct CompileOptions {
    /// Discovered/configured rc executable.
    pub rc: PathBuf,
    /// Explicit Wine binary for a `.exe` rc off Windows;
    /// `None` off Windows = refuse with the unproven
    /// wording rather than spawn a Windows binary raw.
    pub wine: Option<PathBuf>,
    pub timeout: Duration,
    /// Replace existing loose outputs (GUI confirm).
    pub overwrite: bool,
    /// Base model bytes helpers/physics graft from.
    pub base_model: Option<Vec<u8>>,
}

impl CompileOptions {
    #[must_use]
    pub const fn new(rc: PathBuf) -> Self {
        CompileOptions {
            rc,
            wine: None,
            timeout: Duration::from_secs(300),
            overwrite: false,
            base_model: None,
        }
    }
}

/// Compile outcome: every written loose file (inner path
/// + disk path), grafted chunk names, named warnings.
#[derive(Debug, Clone, Default)]
pub struct CompileReport {
    pub kind: Option<CompileKind>,
    pub written: Vec<(String, PathBuf)>,
    pub grafted: Vec<String>,
    pub warnings: Vec<String>,
    /// True when rc ran through Wine (unproven path).
    pub via_wine: bool,
}

/// Safe inner path check: `Objects/…`-shaped, no
/// traversal/absolute/drive, forward slashes out.
fn safe_inner(inner: &str) -> Result<String> {
    let inner = inner.replace('\\', "/");
    let inner = inner.trim().trim_start_matches('/');
    if inner.is_empty()
        || inner
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
        || inner.contains(':')
    {
        return Err(Error::msg(format!(
            "model inner path '{inner}' is not a safe relative path"
        )));
    }
    Ok(inner.to_owned())
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `.mtl` in compiled material-slot order: one
/// SubMaterial per manifest slot, in order, textures as
/// authored (`.dds` spelling for compiled textures).
#[must_use]
pub fn material_file_xml(slots: &[MaterialSlot]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\"?>\n<Material MtlFlags=\"524544\" Shader=\"Illum\" GenMask=\"0\" StringGenMask=\"%STREAM_UV2\">\n <SubMaterials>\n",
    );
    for slot in slots {
        let _ = write!(out,
            "  <Material Name=\"{}\" MtlFlags=\"524544\" Shader=\"{}\" GenMask=\"0\" StringGenMask=\"\" SurfaceType=\"{}\">\n   <Textures>\n",
            xml_escape(&slot.name),
            xml_escape(if slot.shader.is_empty() { "Illum" } else { &slot.shader }),
            xml_escape(&slot.surface_type),
        );
        for (map, file) in &slot.textures {
            let _ = writeln!(
                out,
                "    <Texture Map=\"{}\" File=\"{}\"/>",
                xml_escape(map),
                xml_escape(&dds_spelling(file)),
            );
        }
        out.push_str("   </Textures>\n  </Material>\n");
    }
    out.push_str(" </SubMaterials>\n</Material>\n");
    out
}

fn dds_spelling(file: &str) -> String {
    let file = file.replace('\\', "/");
    match file.rsplit_once('.') {
        Some((stem, ext))
            if matches!(
                ext.to_ascii_lowercase().as_str(),
                "tif" | "tiff" | "png" | "tga" | "jpg" | "jpeg"
            ) =>
        {
            format!("{stem}.dds")
        }
        _ => file,
    }
}

/// `.cdf` for a rigged compile: skeleton `<Model>` plus
/// one CA_SKIN attachment per part, against the original
/// game skeleton (never a re-exported one).
#[must_use]
pub fn cdf_xml(skeleton: &str, parts: &[String]) -> String {
    let mut out = String::from("<?xml version=\"1.0\"?>\n<CharacterDefinition>\n");
    let _ = write!(
        out,
        " <Model File=\"{}\"/>\n <AttachmentList>\n",
        xml_escape(&skeleton.replace('\\', "/"))
    );
    for (i, part) in parts.iter().enumerate() {
        let name = part
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(part)
            .rsplit_once('.')
            .map_or(part.as_str(), |(stem, _)| stem);
        let _ = writeln!(
            out,
            "  <Attachment AName=\"{}\" Type=\"CA_SKIN\" Binding=\"{}\" Flags=\"0\"/>",
            xml_escape(&format!("{name}_{i}")),
            xml_escape(&part.replace('\\', "/")),
        );
    }
    out.push_str(" </AttachmentList>\n</CharacterDefinition>\n");
    out
}

// --- CrCh chunk grafting -------------------------------------------

#[derive(Debug, Clone)]
struct RawChunk {
    chunk_type: i16,
    version: i16,
    id: i32,
    data: Vec<u8>,
}

/// Parse a CrCh chunk table (the `.cgf`/`.skin` container
/// shape `skin` already proves: 16-byte header, 16-byte
/// table entries). `None` = not provably that shape.
fn parse_chunks(bytes: &[u8]) -> Option<Vec<RawChunk>> {
    if bytes.len() < 16 || &bytes[..4] != b"CrCh" {
        return None;
    }
    let read_i32 = |at: usize| -> Option<i32> {
        Some(i32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let count = read_i32(8)?;
    let table = read_i32(12)?;
    if !(0..=100_000).contains(&count) || table < 16 {
        return None;
    }
    let mut chunks = Vec::new();
    let mut ids = std::collections::HashSet::new();
    for i in 0..count as usize {
        let at = table as usize + i * 16;
        let chunk_type = i16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?);
        let version = i16::from_le_bytes(bytes.get(at + 2..at + 4)?.try_into().ok()?);
        let id = read_i32(at + 4)?;
        let size = read_i32(at + 8)?;
        let offset = read_i32(at + 12)?;
        if size < 0 || offset < 16 || !ids.insert(id) {
            return None;
        }
        let data = bytes
            .get(offset as usize..offset as usize + size as usize)?
            .to_vec();
        chunks.push(RawChunk {
            chunk_type,
            version,
            id,
            data,
        });
    }
    Some(chunks)
}

fn rebuild_chunks(version: i32, chunks: &[RawChunk]) -> Vec<u8> {
    let table_end = 16 + chunks.len() * 16;
    let mut out = Vec::new();
    out.extend_from_slice(b"CrCh");
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&(chunks.len() as i32).to_le_bytes());
    out.extend_from_slice(&16i32.to_le_bytes());
    out.resize(table_end, 0);
    for (i, chunk) in chunks.iter().enumerate() {
        let offset = out.len();
        out.extend_from_slice(&chunk.data);
        let at = 16 + i * 16;
        out[at..at + 2].copy_from_slice(&chunk.chunk_type.to_le_bytes());
        out[at + 2..at + 4].copy_from_slice(&chunk.version.to_le_bytes());
        out[at + 4..at + 8].copy_from_slice(&chunk.id.to_le_bytes());
        out[at + 8..at + 12].copy_from_slice(&(chunk.data.len() as i32).to_le_bytes());
        out[at + 12..at + 16].copy_from_slice(&(offset as i32).to_le_bytes());
    }
    out
}

fn chunk_contains(chunk: &RawChunk, needle: &str) -> bool {
    let needle = needle.as_bytes();
    !needle.is_empty()
        && chunk
            .data
            .windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle))
}

/// Graft helper/physics chunks from `base` into
/// `compiled` when provable: both parse as CrCh, a base
/// chunk carries a wanted helper/proxy name the compiled
/// file lacks, and its chunk id is free (or renumbered
/// above every compiled id — ids are table-local). Chunk
/// payloads move verbatim. Returns (bytes, grafted
/// names, ungrafted names); unprovable shapes graft
/// nothing and name everything.
#[must_use]
pub fn graft_helper_chunks(
    compiled: &[u8],
    base: &[u8],
    wanted: &[String],
) -> (Vec<u8>, Vec<String>, Vec<String>) {
    let (Some(mut chunks), Some(base_chunks)) = (parse_chunks(compiled), parse_chunks(base)) else {
        return (compiled.to_vec(), Vec::new(), wanted.to_vec());
    };
    let version = i32::from_le_bytes(compiled[4..8].try_into().expect("CrCh header checked"));
    let mut grafted = Vec::new();
    let mut next_id = chunks.iter().map(|c| c.id).max().unwrap_or(0) + 1;
    for name in wanted {
        if chunks.iter().any(|c| chunk_contains(c, name)) {
            grafted.push(name.clone());
            continue;
        }
        let Some(source) = base_chunks.iter().find(|c| chunk_contains(c, name)) else {
            continue;
        };
        let mut chunk = source.clone();
        if chunks.iter().any(|c| c.id == chunk.id) {
            chunk.id = next_id;
            next_id += 1;
        }
        chunks.push(chunk);
        grafted.push(name.clone());
    }
    let ungrafted: Vec<String> = wanted
        .iter()
        .filter(|n| !grafted.contains(n))
        .cloned()
        .collect();
    if grafted.is_empty() {
        return (compiled.to_vec(), grafted, ungrafted);
    }
    (rebuild_chunks(version, &chunks), grafted, ungrafted)
}

/// Run rc (directly, or through the configured Wine for
/// a `.exe` off Windows) bounded; non-zero/timeout is an
/// error carrying the output tail.
fn run_rc(options: &CompileOptions, args: &[std::ffi::OsString], cwd: &Path) -> Result<bool> {
    let is_exe = options
        .rc
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    let (program, full_args, via_wine) = if is_exe && std::env::consts::OS != "windows" {
        match &options.wine {
            Some(wine) => {
                let mut full = vec![options.rc.clone().into_os_string()];
                full.extend(args.iter().cloned());
                (wine.clone(), full, true)
            }
            None => {
                return Err(Error::msg(format!(
                    "{} is a Windows binary and no Wine is configured: \
                     rc.exe compile is Windows-first and Linux/macOS via \
                     Wine/Proton is unproven — configure Wine explicitly \
                     to try it, or compile on Windows",
                    options.rc.display()
                )));
            }
        }
    } else {
        (options.rc.clone(), args.to_vec(), false)
    };
    let output = run_bounded(&program, &full_args, cwd, options.timeout)?;
    if output.timed_out {
        return Err(Error::msg(format!(
            "rc.exe timed out after {:?}: {}",
            options.timeout,
            output.output_tail(500)
        )));
    }
    if !output.success() {
        return Err(Error::msg(format!(
            "rc.exe failed (exit {:?}): {}",
            output.status,
            output.output_tail(500)
        )));
    }
    Ok(via_wine)
}

fn write_loose(
    report: &mut CompileReport,
    mod_dir: &Path,
    inner: &str,
    bytes: &[u8],
    overwrite: bool,
) -> Result<()> {
    let inner = safe_inner(inner)?;
    let dest = mod_dir.join("Data").join(&inner);
    if dest.exists() && !overwrite {
        return Err(Error::msg(format!(
            "{} already exists; confirm overwrite to replace the loose model file",
            dest.display()
        )));
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| Error::msg(format!("could not create {}: {e}", parent.display())))?;
    }
    crate::util::write_atomic(&dest, bytes)?;
    report.written.push((inner, dest));
    Ok(())
}

/// Compile one Blender export into loose mod files.
/// `source` is the FBX (static) / DAE (rigged);
/// `manifest` its sidecar (absent = warnings, defaults);
/// `mod_dir` the mod folder outputs land under
/// (`Data/<inner>`, existing export path packs them).
/// Staging is a temp folder beside the source, removed
/// afterwards; nothing outside `mod_dir` is written.
pub fn compile_model(
    source: &Path,
    manifest: Option<&ModelManifest>,
    mod_dir: &Path,
    options: &CompileOptions,
) -> Result<CompileReport> {
    let kind = manifest
        .and_then(|m| m.kind)
        .or_else(|| CompileKind::from_source(source))
        .ok_or_else(|| {
            Error::msg(format!(
                "{} is not a Blender model export (.fbx static / .dae rigged)",
                source.display()
            ))
        })?;
    if !source.is_file() {
        return Err(Error::msg(format!(
            "model export not found: {}",
            source.display()
        )));
    }
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "model".into());
    let default_inner;
    let inner_path = if let Some(path) = manifest.and_then(|m| m.inner_path.as_deref()) {
        path
    } else {
        default_inner = format!("Objects/{stem}.{}", kind.output_ext());
        &default_inner
    };
    let inner = safe_inner(inner_path)?;
    let inner_dir = inner
        .rsplit_once('/')
        .map_or(String::new(), |(dir, _)| dir.to_owned());
    let mut report = CompileReport {
        kind: Some(kind),
        ..CompileReport::default()
    };
    if manifest.is_none() {
        report.warnings.push(
            "no modforge-model.json sidecar: material-slot order, helpers, \
             physics proxies and textures are unknown to the compile"
                .into(),
        );
    }
    // Staging beside the source (rc resolves relative
    // texture paths from the source folder); cleaned up
    // on every path out.
    let staging = source
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".modforge-rc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|e| Error::msg(format!("could not create {}: {e}", staging.display())))?;
    let result = compile_staged(
        source,
        manifest,
        mod_dir,
        options,
        kind,
        &inner,
        &inner_dir,
        &staging,
        &mut report,
    );
    let _ = std::fs::remove_dir_all(&staging);
    result?;
    Ok(report)
}

#[allow(clippy::too_many_arguments, reason = "one compile's staged inputs")]
fn compile_staged(
    source: &Path,
    manifest: Option<&ModelManifest>,
    mod_dir: &Path,
    options: &CompileOptions,
    kind: CompileKind,
    inner: &str,
    inner_dir: &str,
    staging: &Path,
    report: &mut CompileReport,
) -> Result<()> {
    let source_abs = source
        .canonicalize()
        .unwrap_or_else(|_| source.to_path_buf());
    let cwd = source_abs.parent().unwrap_or_else(|| Path::new("."));
    let args: Vec<std::ffi::OsString> = vec![
        source_abs.clone().into_os_string(),
        format!("/targetdir={}", staging.display()).into(),
        "/p=pc".into(),
    ];
    report.via_wine = run_rc(options, &args, cwd)?;
    if report.via_wine {
        report.warnings.push(
            "rc.exe ran through Wine: Linux/macOS Wine/Proton compile is \
             unproven — verify the model in game before shipping"
                .into(),
        );
    }
    // Locate the compiled model in staging (rc output
    // placement is unproven; search bounded, name misses).
    let want_ext = kind.output_ext();
    let mut found: Vec<PathBuf> = Vec::new();
    collect_files(staging, 3, &mut found);
    let compiled_path = found
        .iter()
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(want_ext))
        })
        .min_by_key(|p| p.components().count())
        .cloned()
        .ok_or_else(|| {
            Error::msg(format!(
                "rc.exe exited 0 but produced no .{want_ext} under {} \
                 (output placement unproven on this rc build)",
                staging.display()
            ))
        })?;
    let mut compiled = std::fs::read(&compiled_path)
        .map_err(|e| Error::msg(format!("could not read {}: {e}", compiled_path.display())))?;
    if parse_chunks(&compiled).is_none() {
        return Err(Error::msg(format!(
            "rc.exe output {} is not a CrCh model (magic/chunk table \
             unprovable); refusing to ship it as loose mod files",
            compiled_path.display()
        )));
    }
    // Helper/physics grafting from the base model.
    let mut wanted: Vec<String> = manifest
        .map(|m| {
            m.helpers
                .iter()
                .map(|h| h.name.clone())
                .chain(m.physics_proxies.iter().cloned())
                .collect()
        })
        .unwrap_or_default();
    wanted.sort();
    wanted.dedup();
    if !wanted.is_empty() {
        match &options.base_model {
            Some(base) => {
                let (bytes, grafted, ungrafted) = graft_helper_chunks(&compiled, base, &wanted);
                compiled = bytes;
                report.grafted = grafted;
                for name in ungrafted {
                    report.warnings.push(format!(
                        "helper/physics '{name}' not grafted: no provable \
                         chunk carrying it in the base model (or the base \
                         shape is unprovable) — recreate it in Blender/rc \
                         or it will be missing in game"
                    ));
                }
            }
            None => {
                for name in &wanted {
                    report.warnings.push(format!(
                        "helper/physics '{name}' cannot be grafted: no base \
                         model supplied — if rc did not carry it from the \
                         export it will be missing in game"
                    ));
                }
            }
        }
    }
    write_loose(report, mod_dir, inner, &compiled, options.overwrite)?;
    // Material file in slot order. An rc-produced .mtl
    // with the same slot set is reordered to manifest
    // order; a differing set is kept and named (never
    // silently replaced).
    let mtl_inner = format!(
        "{}{}.mtl",
        if inner_dir.is_empty() {
            String::new()
        } else {
            format!("{inner_dir}/")
        },
        inner
            .rsplit('/')
            .next()
            .unwrap_or(inner)
            .rsplit_once('.')
            .map_or(inner, |(stem, _)| stem)
    );
    let rc_mtl = found
        .iter()
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("mtl")));
    let slots = manifest.map_or(&[][..], |m| &m.materials[..]);
    if !slots.is_empty() {
        let manifest_names: Vec<&str> = slots.iter().map(|s| s.name.as_str()).collect();
        match rc_mtl.and_then(|p| std::fs::read(p).ok()) {
            Some(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                let rc_names = material_names(&text);
                let same_set = rc_names.len() == manifest_names.len()
                    && manifest_names
                        .iter()
                        .all(|n| rc_names.iter().any(|r| r.eq_ignore_ascii_case(n)));
                if same_set && rc_names != manifest_names {
                    report.warnings.push(format!(
                        "rc .mtl material order {rc_names:?} differs from Blender \
                         slot order {manifest_names:?}; writing slot order"
                    ));
                    write_loose(
                        report,
                        mod_dir,
                        &mtl_inner,
                        material_file_xml(slots).as_bytes(),
                        options.overwrite,
                    )?;
                } else if same_set {
                    write_loose(report, mod_dir, &mtl_inner, &bytes, options.overwrite)?;
                } else {
                    report.warnings.push(format!(
                        "rc .mtl materials {rc_names:?} do not match Blender slots \
                         {manifest_names:?}; keeping the rc .mtl verbatim — slot order \
                         unproven"
                    ));
                    write_loose(report, mod_dir, &mtl_inner, &bytes, options.overwrite)?;
                }
            }
            None => {
                write_loose(
                    report,
                    mod_dir,
                    &mtl_inner,
                    material_file_xml(slots).as_bytes(),
                    options.overwrite,
                )?;
            }
        }
    } else if let Some(bytes) = rc_mtl.and_then(|p| std::fs::read(p).ok()) {
        write_loose(report, mod_dir, &mtl_inner, &bytes, options.overwrite)?;
    } else {
        report
            .warnings
            .push("no .mtl produced and no material slots in the manifest".into());
    }
    // Textures: compile sources through rc to DDS, copy
    // already-DDS verbatim; each named on failure.
    if let Some(manifest) = manifest {
        for texture in &manifest.textures {
            compile_texture(texture, source, inner_dir, mod_dir, options, report)?;
        }
    }
    // Rigged: .cdf against the original skeleton.
    if kind == CompileKind::Rigged {
        let skeleton = manifest.and_then(|m| m.skeleton.clone());
        match skeleton {
            Some(skeleton) => {
                let parts = if manifest.is_some_and(|m| !m.cdf_parts.is_empty()) {
                    manifest.map(|m| m.cdf_parts.clone()).unwrap_or_default()
                } else {
                    vec![inner.to_owned()]
                };
                let cdf_inner = format!(
                    "{}{}.cdf",
                    if inner_dir.is_empty() {
                        String::new()
                    } else {
                        format!("{inner_dir}/")
                    },
                    inner
                        .rsplit('/')
                        .next()
                        .unwrap_or(inner)
                        .rsplit_once('.')
                        .map_or(inner, |(stem, _)| stem)
                );
                write_loose(
                    report,
                    mod_dir,
                    &cdf_inner,
                    cdf_xml(&skeleton, &parts).as_bytes(),
                    options.overwrite,
                )?;
            }
            None => report.warnings.push(
                "rigged compile without a skeleton reference: no .cdf \
                 generated — set modforge_skeleton in Blender / skeleton \
                 in modforge-model.json"
                    .into(),
            ),
        }
    }
    Ok(())
}

fn material_names(mtl: &str) -> Vec<String> {
    // SubMaterial Name="…" in document order (the outer
    // Material usually has no Name; a named outer counts
    // only when it is the sole material).
    let mut names = Vec::new();
    for part in mtl.split("Name=\"").skip(1) {
        if let Some(end) = part.find('"') {
            names.push(part[..end].to_owned());
        }
    }
    names
}

fn compile_texture(
    texture: &str,
    source: &Path,
    inner_dir: &str,
    mod_dir: &Path,
    options: &CompileOptions,
    report: &mut CompileReport,
) -> Result<()> {
    let source_dir = source.parent().unwrap_or_else(|| Path::new("."));
    let path = if Path::new(texture).is_absolute() {
        PathBuf::from(texture)
    } else {
        source_dir.join(texture)
    };
    if !path.is_file() {
        report
            .warnings
            .push(format!("texture not found, not compiled: {texture}"));
        return Ok(());
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "texture".into());
    let dds_name = dds_spelling(&file_name);
    let inner = if inner_dir.is_empty() {
        dds_name
    } else {
        format!("{inner_dir}/{dds_name}")
    };
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("dds"))
    {
        let bytes = std::fs::read(&path)
            .map_err(|e| Error::msg(format!("could not read {}: {e}", path.display())))?;
        write_loose(report, mod_dir, &inner, &bytes, options.overwrite)?;
        return Ok(());
    }
    let staging = source_dir.join(format!(".modforge-rc-tex-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|e| Error::msg(format!("could not create {}: {e}", staging.display())))?;
    let args: Vec<std::ffi::OsString> = vec![
        path.canonicalize()
            .unwrap_or_else(|_| path.clone())
            .into_os_string(),
        format!("/targetdir={}", staging.display()).into(),
        "/p=pc".into(),
    ];
    let outcome = run_rc(options, &args, source_dir);
    let mut files = Vec::new();
    collect_files(&staging, 3, &mut files);
    let dds = files
        .iter()
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dds")));
    match (outcome, dds) {
        (Ok(_), Some(dds)) => {
            let bytes = std::fs::read(dds)
                .map_err(|e| Error::msg(format!("could not read {}: {e}", dds.display())))?;
            if bytes.len() < 4 || &bytes[..4] != b"DDS " {
                report.warnings.push(format!(
                    "rc texture output for {texture} is not DDS; not shipped"
                ));
            } else {
                write_loose(report, mod_dir, &inner, &bytes, options.overwrite)?;
            }
        }
        (Ok(_), None) => report.warnings.push(format!(
            "rc produced no DDS for texture {texture}; not shipped"
        )),
        (Err(e), _) => report
            .warnings
            .push(format!("texture {texture} compile failed: {e}")),
    }
    let _ = std::fs::remove_dir_all(&staging);
    Ok(())
}

fn collect_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_file() {
            out.push(path);
        } else if path.is_dir() && depth > 0 {
            collect_files(&path, depth - 1, out);
        }
    }
}

#[cfg(test)]
mod tests;
