//! Model export stage 2: rigged `.skin` / `.chr` skeleton
//! resolution, `.cdf` multi-part characters, provable UV
//! injection into converter GLBs, and the explicit Blender
//! import script (proxy segregation + duplicate-armature
//! merge). Own implementation from the ROADMAP pipeline
//! description; the external converter is only invoked
//! (GPL boundary in the parent module), no converter or
//! ModMaster code is copied. Real-model/converter/Blender
//! verification is 🖥️ — none exists in the sandbox, so
//! every unproven shape warns by name instead of guessing.

use super::{
    chunk_table_full, convert_one, file_name_of, folder_of, join_inner, printable_runs, stem_of,
    validate_glb, ExportOptions, ExportReport, ExportedPart, ModelKind, ModelSource, SkeletonHow,
    UvOutcome,
};
use crate::error::{Error, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Marker in every generated Blender script, so a
/// pre-existing user file at the script path is never
/// silently overwritten and `open_in_blender` can tell a
/// rigged script from the plain one-shot import.
pub(super) const SCRIPT_MARKER: &str = "ModForge rigged import script (generated, explicit)";

/// One `.cdf` attachment (any `Type`; only `CA_SKIN`
/// parts convert, the rest are named as skipped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdfAttachment {
    pub name: String,
    pub kind: String,
    pub binding: Option<String>,
    pub material: Option<String>,
}

/// A parsed `.cdf`: skeleton reference plus attachments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdfInfo {
    /// `<Model File>` — the skeleton (usually `.chr`).
    pub skeleton_ref: Option<String>,
    pub skeleton_material: Option<String>,
    pub attachments: Vec<CdfAttachment>,
}

impl CdfInfo {
    /// The `CA_SKIN` parts that convert.
    pub fn skin_parts(&self) -> impl Iterator<Item = &CdfAttachment> {
        self.attachments
            .iter()
            .filter(|a| a.kind.eq_ignore_ascii_case("CA_SKIN"))
    }
}

fn attr_ci<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.trim().is_empty())
}

/// Parse `.cdf` bytes into skeleton + attachments.
/// `Err` names why it is not a character definition.
pub fn parse_cdf(bytes: &[u8]) -> Result<CdfInfo> {
    let cdf = crate::formats::CharacterDefinition::parse(bytes).ok_or_else(|| {
        Error::msg("not a .cdf character definition (no <CharacterDefinition> root)")
    })?;
    let mut info = CdfInfo {
        skeleton_ref: None,
        skeleton_material: None,
        attachments: Vec::new(),
    };
    for section in &cdf.sections {
        if section.tag.eq_ignore_ascii_case("Model") {
            if info.skeleton_ref.is_none() {
                info.skeleton_ref = attr_ci(&section.attrs, "File").map(str::to_owned);
                info.skeleton_material = attr_ci(&section.attrs, "Material").map(str::to_owned);
            }
        } else if section.tag.eq_ignore_ascii_case("AttachmentList") {
            for child in &section.children {
                if !child.tag.eq_ignore_ascii_case("Attachment") {
                    continue;
                }
                info.attachments.push(CdfAttachment {
                    name: attr_ci(&child.attrs, "AName")
                        .unwrap_or("(unnamed)")
                        .to_owned(),
                    kind: attr_ci(&child.attrs, "Type").unwrap_or("").to_owned(),
                    binding: attr_ci(&child.attrs, "Binding").map(str::to_owned),
                    material: attr_ci(&child.attrs, "Material").map(str::to_owned),
                });
            }
        }
    }
    Ok(info)
}

/// Resolve a `.cdf`/attachment reference against the
/// source: as written (root-relative), in the referencing
/// file's folder, bare name in that folder, each with the
/// fallback extension appended when missing.
fn resolve_reference(
    source: &dyn ModelSource,
    from_inner: &str,
    reference: &str,
    fallback_ext: Option<&str>,
) -> Option<(String, Vec<u8>)> {
    let normalized = reference.replace('\\', "/");
    let normalized = normalized.trim().trim_start_matches('/');
    if normalized.is_empty() || normalized.split('/').any(|part| part == "..") {
        return None;
    }
    let folder = folder_of(from_inner);
    let mut candidates = vec![
        normalized.to_owned(),
        join_inner(folder, normalized),
        join_inner(folder, file_name_of(normalized)),
    ];
    if let Some(ext) = fallback_ext
        && !crate::util::ends_with_ignore_case(normalized, &format!(".{ext}"))
    {
        candidates.push(format!("{normalized}.{ext}"));
        candidates.push(join_inner(folder, &format!("{normalized}.{ext}")));
        candidates.push(join_inner(
            folder,
            &format!("{}.{ext}", file_name_of(normalized)),
        ));
    }
    let mut seen = HashSet::new();
    for candidate in candidates {
        if seen.insert(candidate.to_ascii_lowercase())
            && let Some(found) = source.read(&candidate)
        {
            return Some(found);
        }
    }
    None
}

/// Skeleton resolution result: the found skeleton (inner,
/// bytes, how) or named warnings explaining the miss.
#[derive(Debug, Clone)]
pub struct SkeletonResolution {
    pub found: Option<(String, Vec<u8>, SkeletonHow)>,
    pub warnings: Vec<String>,
}

/// Resolve the skeleton for a loose `.skin` / `.chr`:
/// `.chr` is its own skeleton; `.skin` tries an embedded
/// `.chr` path, same-stem `.chr`, a folder `.cdf`
/// referencing it (its `<Model>`), then the folder's only
/// `.chr`. Ambiguity is named, never guessed.
#[must_use]
pub fn resolve_skeleton(
    source: &dyn ModelSource,
    model_inner: &str,
    model_bytes: &[u8],
) -> SkeletonResolution {
    let mut warnings = Vec::new();
    if crate::util::ends_with_ignore_case(model_inner, ".chr") {
        return SkeletonResolution {
            found: Some((
                model_inner.to_owned(),
                model_bytes.to_vec(),
                SkeletonHow::Itself,
            )),
            warnings,
        };
    }
    // Embedded .chr path string.
    for run in printable_runs(model_bytes) {
        if crate::util::ends_with_ignore_case(&run, ".chr") && run.len() > 4 {
            if let Some((inner, bytes)) = resolve_reference(source, model_inner, &run, None) {
                return SkeletonResolution {
                    found: Some((inner, bytes, SkeletonHow::EmbeddedPath)),
                    warnings,
                };
            }
            warnings.push(format!(
                "embedded skeleton path '{run}' did not resolve in the source"
            ));
            break;
        }
    }
    let folder = folder_of(model_inner);
    let same_stem = join_inner(folder, &format!("{}.chr", stem_of(model_inner)));
    if let Some((inner, bytes)) = source.read(&same_stem) {
        return SkeletonResolution {
            found: Some((inner, bytes, SkeletonHow::SameStem)),
            warnings,
        };
    }
    // A .cdf in the folder referencing this skin.
    let mut cdf_models: Vec<String> = Vec::new();
    let mut folder_chrs: Vec<String> = Vec::new();
    for inner in source.folder_inners(folder) {
        if crate::util::ends_with_ignore_case(&inner, ".chr") {
            folder_chrs.push(inner.clone());
        }
        if crate::util::ends_with_ignore_case(&inner, ".cdf")
            && let Some((_, bytes)) = source.read(&inner)
            && let Ok(info) = parse_cdf(&bytes)
            && info.skin_parts().any(|part| {
                part.binding.as_deref().is_some_and(|binding| {
                    // Path-shape match: the skin itself need
                    // not be readable through the source
                    // (carried bytes) for the .cdf to name it.
                    let normalized = binding.replace('\\', "/");
                    let normalized = normalized.trim().trim_start_matches('/');
                    let folder = folder_of(&inner);
                    [
                        normalized.to_owned(),
                        join_inner(folder, normalized),
                        join_inner(folder, file_name_of(normalized)),
                        format!("{normalized}.skin"),
                        join_inner(folder, &format!("{normalized}.skin")),
                    ]
                    .iter()
                    .any(|candidate| candidate.eq_ignore_ascii_case(model_inner))
                })
            })
            && let Some(skeleton_ref) = &info.skeleton_ref
        {
            cdf_models.push(format!("{inner} -> {skeleton_ref}"));
            if let Some((found, bytes)) =
                resolve_reference(source, &inner, skeleton_ref, Some("chr"))
            {
                return SkeletonResolution {
                    found: Some((found, bytes, SkeletonHow::CharacterDefinition)),
                    warnings,
                };
            }
        }
    }
    if !cdf_models.is_empty() {
        warnings.push(format!(
            "folder .cdf skeleton reference(s) did not resolve: {}",
            cdf_models.join(", ")
        ));
    }
    folder_chrs.sort_by(|a, b| crate::util::cmp_ignore_ascii_case(a, b));
    folder_chrs.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    match folder_chrs.len() {
        1 => {
            let candidate = folder_chrs.remove(0);
            if let Some((inner, bytes)) = source.read(&candidate) {
                SkeletonResolution {
                    found: Some((inner, bytes, SkeletonHow::OnlyInFolder)),
                    warnings,
                }
            } else {
                warnings.push(format!("skeleton {candidate} listed but unreadable"));
                SkeletonResolution {
                    found: None,
                    warnings,
                }
            }
        }
        0 => {
            warnings.push(format!(
                "no skeleton resolved for {model_inner}: no embedded .chr path, \
                 no same-stem {same_stem}, no referencing .cdf, no .chr in the \
                 model folder; converting without a staged skeleton (the GLB \
                 may be unrigged)"
            ));
            SkeletonResolution {
                found: None,
                warnings,
            }
        }
        _ => {
            warnings.push(format!(
                "no skeleton chosen for {model_inner}: {} .chr files in the model \
                 folder and none matches ({}); converting without a staged \
                 skeleton (the GLB may be unrigged)",
                folder_chrs.len(),
                folder_chrs.join(", ")
            ));
            SkeletonResolution {
                found: None,
                warnings,
            }
        }
    }
}

/// UVs proven from `.skin` chunk data, or the reason they
/// cannot be proven. Proof, deliberately strict (a wrong
/// UV set is worse than a named miss): exactly one mesh
/// chunk (type `0x1000`, the chunk the hiding-group parser
/// already walks; vertex count at header offset 8), and
/// exactly one sibling chunk referenced by id from the
/// mesh header whose payload is exactly the vertex count
/// of `f32` UV pairs (bare, or behind the 24-byte data
/// header whose count field matches), all finite and in a
/// plausible UV range, not all zero.
pub fn skin_uvs(model_bytes: &[u8]) -> std::result::Result<Vec<(f32, f32)>, String> {
    const CHUNK_MESH: i16 = 0x1000;
    let chunks =
        chunk_table_full(model_bytes).ok_or_else(|| "no readable CrCh chunk table".to_owned())?;
    let meshes: Vec<_> = chunks
        .iter()
        .filter(|chunk| chunk.chunk_type == CHUNK_MESH)
        .collect();
    let [mesh] = meshes.as_slice() else {
        return Err(format!(
            "{} mesh chunks (UV-to-primitive mapping unprovable)",
            meshes.len()
        ));
    };
    let read_i32 = |data: &[u8], at: usize| -> Option<i32> {
        data.get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map(i32::from_le_bytes)
    };
    let vertices = read_i32(mesh.payload, 8)
        .filter(|n| (1..=10_000_000).contains(n))
        .ok_or_else(|| "mesh chunk vertex count unreadable".to_owned())?
        as usize;
    // Chunk ids the mesh header references.
    let header_len = mesh.payload.len().min(64);
    let referenced: HashSet<i32> = (0..header_len.saturating_sub(3))
        .step_by(4)
        .filter_map(|at| read_i32(mesh.payload, at))
        .collect();
    let mut candidates: Vec<&[u8]> = Vec::new();
    for chunk in &chunks {
        if chunk.id == mesh.id || !referenced.contains(&chunk.id) {
            continue;
        }
        let bare = chunk.payload.len() == vertices * 8;
        let headed = chunk.payload.len() == 24 + vertices * 8
            && read_i32(chunk.payload, 8) == i32::try_from(vertices).ok();
        if bare {
            candidates.push(chunk.payload);
        } else if headed {
            candidates.push(&chunk.payload[24..]);
        }
    }
    let [payload] = candidates.as_slice() else {
        return Err(format!(
            "{} UV-shaped chunk(s) referenced by the mesh header for \
             {vertices} vertices (need exactly one)",
            candidates.len()
        ));
    };
    let mut uvs = Vec::with_capacity(vertices);
    let mut any_nonzero = false;
    for pair in payload.as_chunks::<8>().0 {
        let u = f32::from_le_bytes(pair[0..4].try_into().expect("8-byte chunk"));
        let v = f32::from_le_bytes(pair[4..8].try_into().expect("8-byte chunk"));
        if !u.is_finite() || !v.is_finite() || u.abs() > 16.0 || v.abs() > 16.0 {
            return Err(format!(
                "UV-shaped chunk holds implausible values ({u}, {v})"
            ));
        }
        any_nonzero |= u != 0.0 || v != 0.0;
        uvs.push((u, v));
    }
    if !any_nonzero {
        return Err("UV-shaped chunk is all zero (padding, not UVs)".to_owned());
    }
    Ok(uvs)
}

/// Inject missing UVs into a converter GLB from `.skin`
/// chunk data. Only the provable shape is touched: a
/// single primitive with a `POSITION` count equal to the
/// skin vertex count and no `TEXCOORD_0`. Returns the
/// (possibly unchanged) bytes, the outcome, and a named
/// warning when unproven. The injected GLB is validated
/// before it is returned as success.
#[must_use]
pub fn inject_skin_uvs(
    glb_bytes: &[u8],
    model_bytes: &[u8],
) -> (Vec<u8>, UvOutcome, Option<String>) {
    let unproven = |why: String| (glb_bytes.to_vec(), UvOutcome::Unproven, Some(why));
    if validate_glb(glb_bytes).is_err() {
        return unproven("GLB did not validate; UVs not injected".to_owned());
    }
    // Split the container: JSON chunk + optional BIN chunk.
    let read_u32 = |at: usize| -> usize {
        u32::from_le_bytes(glb_bytes[at..at + 4].try_into().expect("validated")) as usize
    };
    let mut offset = 12usize;
    let mut json: Option<serde_json::Value> = None;
    let mut bin: Vec<u8> = Vec::new();
    while offset + 8 <= glb_bytes.len() {
        let len = read_u32(offset);
        let kind = &glb_bytes[offset + 4..offset + 8];
        let payload = &glb_bytes[offset + 8..offset + 8 + len];
        if kind == b"JSON" {
            json = serde_json::from_slice(payload).ok();
        } else if kind == b"BIN\0" {
            bin = payload.to_vec();
        }
        offset += 8 + len;
    }
    let Some(mut root) = json else {
        return unproven("GLB JSON chunk unreadable; UVs not injected".to_owned());
    };
    let primitives: Vec<&serde_json::Value> = root
        .get("meshes")
        .and_then(serde_json::Value::as_array)
        .map(|meshes| {
            meshes
                .iter()
                .filter_map(|mesh| mesh.get("primitives").and_then(serde_json::Value::as_array))
                .flatten()
                .collect()
        })
        .unwrap_or_default();
    if primitives.is_empty() {
        return unproven("GLB has no mesh primitives; UVs not injected".to_owned());
    }
    let with_uv = primitives
        .iter()
        .filter(|p| {
            p.get("attributes")
                .and_then(|a| a.get("TEXCOORD_0"))
                .is_some()
        })
        .count();
    if with_uv == primitives.len() {
        return (glb_bytes.to_vec(), UvOutcome::AlreadyPresent, None);
    }
    if with_uv > 0 {
        return unproven(format!(
            "GLB has TEXCOORD_0 on {with_uv} of {} primitives; partial UV \
             injection is unprovable",
            primitives.len()
        ));
    }
    if primitives.len() != 1 {
        return unproven(format!(
            "GLB has {} primitives without TEXCOORD_0; which skin vertices \
             belong to which primitive is unprovable",
            primitives.len()
        ));
    }
    let position_accessor = primitives[0]
        .get("attributes")
        .and_then(|a| a.get("POSITION"))
        .and_then(serde_json::Value::as_u64);
    let Some(position_count) = position_accessor.and_then(|index| {
        root.get("accessors")
            .and_then(serde_json::Value::as_array)
            .and_then(|accessors| accessors.get(index as usize))
            .and_then(|accessor| accessor.get("count"))
            .and_then(serde_json::Value::as_u64)
    }) else {
        return unproven("GLB primitive has no readable POSITION count".to_owned());
    };
    let uvs = match skin_uvs(model_bytes) {
        Ok(uvs) => uvs,
        Err(why) => {
            return unproven(format!(
                "missing UVs not injected: {why}; the GLB may be untextured"
            ));
        }
    };
    if uvs.len() as u64 != position_count {
        return unproven(format!(
            "missing UVs not injected: skin chunk holds {} UVs but the GLB \
             primitive has {position_count} positions",
            uvs.len()
        ));
    }
    // Append the UV buffer view + accessor.
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let byte_offset = bin.len();
    let (mut min_u, mut min_v) = (f32::INFINITY, f32::INFINITY);
    let (mut max_u, mut max_v) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for (u, v) in &uvs {
        bin.extend_from_slice(&u.to_le_bytes());
        bin.extend_from_slice(&v.to_le_bytes());
        min_u = min_u.min(*u);
        max_u = max_u.max(*u);
        min_v = min_v.min(*v);
        max_v = max_v.max(*v);
    }
    let buffers = root
        .as_object_mut()
        .expect("glTF root is an object")
        .entry("buffers")
        .or_insert_with(|| serde_json::json!([]));
    let Some(buffers) = buffers.as_array_mut() else {
        return unproven("GLB buffers is not an array; UVs not injected".to_owned());
    };
    if buffers.is_empty() {
        buffers.push(serde_json::json!({ "byteLength": 0 }));
    }
    if buffers[0].get("uri").is_some() {
        return unproven("GLB buffer 0 is external (uri); UVs not injected".to_owned());
    }
    buffers[0]["byteLength"] = serde_json::json!(bin.len());
    let view_index = {
        let views = root
            .as_object_mut()
            .expect("glTF root is an object")
            .entry("bufferViews")
            .or_insert_with(|| serde_json::json!([]));
        let Some(views) = views.as_array_mut() else {
            return unproven("GLB bufferViews is not an array; UVs not injected".to_owned());
        };
        views.push(serde_json::json!({
            "buffer": 0,
            "byteOffset": byte_offset,
            "byteLength": uvs.len() * 8,
            "target": 34962,
        }));
        views.len() - 1
    };
    let accessor_index = {
        let accessors = root
            .as_object_mut()
            .expect("glTF root is an object")
            .entry("accessors")
            .or_insert_with(|| serde_json::json!([]));
        let Some(accessors) = accessors.as_array_mut() else {
            return unproven("GLB accessors is not an array; UVs not injected".to_owned());
        };
        accessors.push(serde_json::json!({
            "bufferView": view_index,
            "componentType": 5126,
            "count": uvs.len(),
            "type": "VEC2",
            "min": [min_u, min_v],
            "max": [max_u, max_v],
        }));
        accessors.len() - 1
    };
    root["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_0"] =
        serde_json::json!(accessor_index);
    let mut json_bytes = serde_json::to_vec(&root).expect("JSON value serializes");
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    if validate_glb(&out).is_err() {
        return unproven("injected GLB failed validation; original kept".to_owned());
    }
    (
        out,
        UvOutcome::Injected {
            vertices: uvs.len(),
        },
        None,
    )
}

/// The explicit Blender import script for rigged/character
/// exports: imports every part GLB beside the script,
/// segregates physics/shadow proxies into their own
/// collection (hidden from renders), and merges duplicate
/// armatures whose bone sets match (meshes repointed at
/// the primary armature; differing bone sets are kept and
/// printed, never destroyed). Generated, user-inspectable,
/// no add-on install, no IPC.
#[must_use]
pub fn blender_rigged_script(
    part_file_names: &[String],
    skeleton_inner: Option<&str>,
    warnings: &[String],
) -> String {
    let mut header = format!(
        "# {SCRIPT_MARKER}\n\
         # Parts: {}\n\
         # Skeleton: {}\n",
        part_file_names.join(", "),
        skeleton_inner.unwrap_or("(none resolved — see warnings)")
    );
    for warning in warnings {
        use std::fmt::Write as _;
        let _ = writeln!(header, "# Warning: {}", warning.replace('\n', " "));
    }
    let parts = part_file_names
        .iter()
        .map(|name| format!("    {name:?},"))
        .collect::<Vec<_>>()
        .join("\n");
    let body = [
        "import os",
        "import bpy",
        "",
        "PARTS = [",
        &parts,
        "]",
        "PROXY_MARKERS = (\"proxy\", \"physics\", \"shadow\", \"$physics\", \"collision\", \"_col\")",
        "",
        "def is_proxy(obj):",
        "    name = obj.name.lower()",
        "    return any(marker in name for marker in PROXY_MARKERS)",
        "",
        "# Start from an empty scene (the default cube/camera/light",
        "# would otherwise join the character).",
        "bpy.ops.object.select_all(action='SELECT')",
        "bpy.ops.object.delete()",
        "",
        "here = os.path.dirname(os.path.abspath(__file__))",
        "for part in PARTS:",
        "    bpy.ops.import_scene.gltf(filepath=os.path.join(here, part))",
        "",
        "# Segregate physics/shadow proxies: own collection,",
        "# hidden from renders, still inspectable.",
        "proxies = [obj for obj in bpy.data.objects if is_proxy(obj)]",
        "if proxies:",
        "    collection = bpy.data.collections.get(\"ModForge Proxies\")",
        "    if collection is None:",
        "        collection = bpy.data.collections.new(\"ModForge Proxies\")",
        "        bpy.context.scene.collection.children.link(collection)",
        "    for obj in proxies:",
        "        for parent in list(obj.users_collection):",
        "            parent.objects.unlink(obj)",
        "        collection.objects.link(obj)",
        "        obj.hide_render = True",
        "    print(\"ModForge: segregated proxies:\", [obj.name for obj in proxies])",
        "",
        "# Merge duplicate armatures (one per converted part):",
        "# only when the bone name sets match exactly. Meshes are",
        "# repointed at the primary armature; a differing armature",
        "# is kept and named, never destroyed.",
        "armatures = [obj for obj in bpy.data.objects if obj.type == 'ARMATURE']",
        "if len(armatures) > 1:",
        "    primary = max(armatures, key=lambda obj: len(obj.data.bones))",
        "    primary_bones = {bone.name for bone in primary.data.bones}",
        "    for other in armatures:",
        "        if other is primary:",
        "            continue",
        "        other_bones = {bone.name for bone in other.data.bones}",
        "        if other_bones != primary_bones:",
        "            print(\"ModForge: keeping armature\", other.name,",
        "                  \"(bone set differs from\", primary.name + \")\")",
        "            continue",
        "        for obj in bpy.data.objects:",
        "            for modifier in obj.modifiers:",
        "                if modifier.type == 'ARMATURE' and modifier.object is other:",
        "                    modifier.object = primary",
        "            if obj.parent is other:",
        "                matrix = obj.matrix_world.copy()",
        "                obj.parent = primary",
        "                obj.matrix_world = matrix",
        "        bpy.data.objects.remove(other, do_unlink=True)",
        "        print(\"ModForge: merged duplicate armature into\", primary.name)",
        "",
        "print(\"ModForge: imported\", len(PARTS), \"part(s)\")",
        "",
    ]
    .join("\n");
    format!("{header}{body}")
}

/// Write a generated script, refusing to overwrite a
/// pre-existing file that is not a ModForge-generated
/// script unless the caller confirmed overwrite.
pub(super) fn write_generated_script(path: &Path, script: &str, overwrite: bool) -> Result<()> {
    if path.exists() && !overwrite {
        let existing = std::fs::read_to_string(path).unwrap_or_default();
        if !existing.contains(SCRIPT_MARKER) {
            return Err(Error::msg(format!(
                "Blender import script not written: {} exists and is not a \
                 ModForge-generated script (refusing to overwrite it)",
                path.display()
            )));
        }
    }
    crate::util::write_atomic(path, script.as_bytes())
}

/// A part GLB file name from its attachment name + model
/// stem, Windows-safe (no separators/reserved/trailing
/// dots or spaces), deduplicated case-insensitively.
fn part_file_name(name: &str, model_inner: &str, taken: &mut HashSet<String>) -> String {
    let sanitize = |text: &str| -> String {
        let cleaned: String = text
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        cleaned.trim_matches(['.', ' ']).to_owned()
    };
    let mut base = sanitize(name);
    let stem = sanitize(stem_of(model_inner));
    if base.is_empty() {
        base.clone_from(&stem);
    } else if !stem.is_empty() && !base.eq_ignore_ascii_case(&stem) {
        base = format!("{base}__{stem}");
    }
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.iter().any(|r| base.eq_ignore_ascii_case(r)) {
        base = format!("{base}_part");
    }
    let mut candidate = format!("{base}.glb");
    let mut n = 2usize;
    while !taken.insert(candidate.to_ascii_lowercase()) {
        candidate = format!("{base}-{n}.glb");
        n += 1;
    }
    candidate
}

/// `.cdf` character export: resolve the skeleton and every
/// `CA_SKIN` part, convert each part through the stage-1
/// pipeline with the skeleton + `.cdf` staged beside it,
/// inject provable UVs, and write part GLBs plus the
/// Blender import script into the folder named by the
/// output stem. Non-`CA_SKIN` attachments and unresolved
/// parts are named warnings, never silent drops; no part
/// converting at all is an error.
pub(super) fn export_character(
    source: &dyn ModelSource,
    cdf_inner: &str,
    cdf_bytes: &[u8],
    output: &Path,
    options: &ExportOptions,
) -> Result<ExportReport> {
    let info = parse_cdf(cdf_bytes)?;
    let folder = output.with_extension("");
    if folder.as_os_str().is_empty() || folder == output {
        return Err(Error::msg(format!(
            "character output stem is empty: {}",
            output.display()
        )));
    }
    if folder.is_file() {
        return Err(Error::msg(format!(
            "{} exists as a file; a .cdf character exports into a folder of that name",
            folder.display()
        )));
    }
    if folder.is_dir()
        && !options.overwrite
        && std::fs::read_dir(&folder).is_ok_and(|mut rd| rd.next().is_some())
    {
        return Err(Error::msg(format!(
            "{} already exists and is not empty; refusing to overwrite without confirmation",
            folder.display()
        )));
    }
    let mut warnings: Vec<String> = Vec::new();
    for attachment in &info.attachments {
        if !attachment.kind.eq_ignore_ascii_case("CA_SKIN") {
            warnings.push(format!(
                "attachment '{}' ({}{}) not converted: only CA_SKIN parts export",
                attachment.name,
                if attachment.kind.is_empty() {
                    "no Type"
                } else {
                    &attachment.kind
                },
                attachment
                    .binding
                    .as_deref()
                    .map_or_else(String::new, |b| format!(", Binding {b}"))
            ));
        }
    }
    // Skeleton.
    let mut skeleton: Option<(String, SkeletonHow)> = None;
    let mut extra_stage: Vec<(String, Vec<u8>)> = vec![(cdf_inner.to_owned(), cdf_bytes.to_vec())];
    match &info.skeleton_ref {
        Some(reference) => match resolve_reference(source, cdf_inner, reference, Some("chr")) {
            Some((inner, bytes)) => {
                extra_stage.push((inner.clone(), bytes));
                skeleton = Some((inner, SkeletonHow::CdfModel));
            }
            None => warnings.push(format!(
                "skeleton '{reference}' from the .cdf Model did not resolve \
                     in the source; converting parts without a staged skeleton \
                     (the GLBs may be unrigged)"
            )),
        },
        None => warnings.push(
            ".cdf has no <Model File> skeleton reference; converting parts \
             without a staged skeleton (the GLBs may be unrigged)"
                .to_owned(),
        ),
    }
    // Resolve every part before converting any, so a miss
    // is named up front rather than after half the work.
    struct Part {
        name: String,
        inner: String,
        bytes: Vec<u8>,
        material: Option<String>,
    }
    let mut parts: Vec<Part> = Vec::new();
    for attachment in info.skin_parts() {
        let Some(binding) = &attachment.binding else {
            warnings.push(format!(
                "CA_SKIN attachment '{}' has no Binding; part not converted",
                attachment.name
            ));
            continue;
        };
        match resolve_reference(source, cdf_inner, binding, Some("skin")) {
            Some((inner, bytes)) => parts.push(Part {
                name: attachment.name.clone(),
                inner,
                bytes,
                material: attachment.material.clone(),
            }),
            None => warnings.push(format!(
                "CA_SKIN attachment '{}' Binding '{binding}' did not resolve \
                 in the source; part not converted",
                attachment.name
            )),
        }
    }
    if parts.is_empty() {
        return Err(Error::msg(format!(
            "{cdf_inner}: no CA_SKIN part could be resolved ({} attachment(s) total); \
             nothing exported. Warnings: {}",
            info.attachments.len(),
            warnings.join("; ")
        )));
    }
    std::fs::create_dir_all(&folder)?;
    // Stale GLBs from an earlier export stay (never deleted
    // silently) but are named; the script imports only the
    // parts written here.
    let mut taken: HashSet<String> = HashSet::new();
    let planned: Vec<String> = parts
        .iter()
        .map(|part| part_file_name(&part.name, &part.inner, &mut taken))
        .collect();
    if let Ok(rd) = std::fs::read_dir(&folder) {
        for entry in rd.filter_map(std::result::Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if crate::util::ends_with_ignore_case(&name, ".glb")
                && !planned.iter().any(|p| p.eq_ignore_ascii_case(&name))
            {
                warnings.push(format!(
                    "stale GLB {name} in {} left in place (not part of this export)",
                    folder.display()
                ));
            }
        }
    }
    let mut exported: Vec<ExportedPart> = Vec::new();
    let mut staged_all: Vec<String> = Vec::new();
    let mut missing_all: Vec<String> = Vec::new();
    let mut converter_output = String::new();
    for (part, file_name) in parts.iter().zip(&planned) {
        let mut converted = convert_one(
            source,
            &part.inner,
            &part.bytes,
            part.material.as_deref(),
            &extra_stage,
            options,
        )
        .map_err(|e| Error::msg(format!("part '{}' ({}): {e}", part.name, part.inner)))?;
        for warning in converted.warnings.drain(..) {
            warnings.push(format!("part '{}': {warning}", part.name));
        }
        let (bytes, uv, warning) = inject_skin_uvs(&converted.glb_bytes, &part.bytes);
        if let Some(warning) = warning {
            warnings.push(format!("part '{}' ({}): {warning}", part.name, part.inner));
        }
        if uv != UvOutcome::Unproven {
            converted.glb_bytes = bytes;
            converted.glb = validate_glb(&converted.glb_bytes)?;
        }
        let part_output = folder.join(file_name);
        crate::util::write_atomic(&part_output, &converted.glb_bytes)?;
        staged_all.extend(converted.staged);
        missing_all.extend(converted.missing_textures);
        converter_output = converted.converter_output;
        exported.push(ExportedPart {
            name: part.name.clone(),
            model_inner: part.inner.clone(),
            output: part_output,
            material: converted.material,
            glb: converted.glb,
            uv,
        });
    }
    let script = blender_rigged_script(
        &planned,
        skeleton.as_ref().map(|(inner, _)| inner.as_str()),
        &warnings,
    );
    let script_path: PathBuf = folder.join("modforge-import.py");
    let blender_script = match write_generated_script(&script_path, &script, options.overwrite) {
        Ok(()) => Some(script_path),
        Err(e) => {
            warnings.push(e.to_string());
            None
        }
    };
    staged_all.sort_by(|a, b| crate::util::cmp_ignore_ascii_case(a, b));
    staged_all.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    missing_all.sort();
    missing_all.dedup();
    let glb = exported
        .first()
        .map(|part| part.glb.clone())
        .expect("parts non-empty checked above");
    Ok(ExportReport {
        output: folder,
        model_inner: cdf_inner.to_owned(),
        kind: ModelKind::Character,
        material: None,
        staged: staged_all,
        missing_textures: missing_all,
        warnings,
        glb,
        parts: exported,
        skeleton,
        blender_script,
        converter_output,
    })
}
