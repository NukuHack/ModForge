//! Model export stages 1–2 (ROADMAP Tier 3): `.cgf` / `.cga`
//! → GLB, rigged `.skin` / `.chr` with skeleton resolution and
//! provable UV injection, and `.cdf` multi-part characters
//! (one GLB per `CA_SKIN` part plus an explicit Blender import
//! script), all by invoking an external Cryengine Converter,
//! plus "Open in Blender" launching Blender with that script.
//!
//! Licensing boundary, deliberate: Cryengine Converter is
//! GPL-2.0, so ModForge only ever runs a user-installed copy as
//! a separate program — never copies, links or bundles it.
//! KCD2-ModMaster (MIT) and the KCD2 Blender Toolkit (no
//! licence file) are design references / detect-only; this is
//! an own implementation from the ROADMAP description, no
//! ModMaster code copied. `rc.exe` round-trip is stage 3 and
//! does not live here.
//!
//! Core owns the whole pipeline so GUI and CLI share it:
//! staging the model + companions (`.cgfm` / `.cgam` /
//! `.skina` / `.skinm`, never standalone exports) out of a
//! [`ModelSource`] (pak entries, loose files, or carried
//! in-memory bytes), embedded material-name extraction,
//! `.mtl` resolution, texture staging with split-DDS
//! combining through the tex engine, converter/Blender
//! discovery, a bounded subprocess run (no shell, timeout,
//! captured output), GLB validation before success, staging
//! cleanup after itself, and never overwriting a user file
//! without the caller's explicit overwrite flag.

use crate::error::{Error, Result};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Which model family an inner path is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelKind {
    /// `.cgf` / `.cga`: one GLB.
    Static,
    /// `.skin` / `.chr`: one GLB, skeleton resolved and
    /// staged beside it, missing UVs injected when provable.
    Rigged,
    /// `.cdf`: a multi-part character — one GLB per
    /// `CA_SKIN` attachment in a folder beside the chosen
    /// output stem, plus a generated Blender import script
    /// that segregates proxies and merges duplicate
    /// armatures.
    Character,
}

/// Model kind for an inner path, `None` for anything else —
/// companions included: `.cgfm` / `.skina` are staged beside
/// their model, never offered as standalone exports.
#[must_use]
pub fn model_kind(inner: &str) -> Option<ModelKind> {
    let lower = inner.rsplit(['/', '\\']).next().unwrap_or(inner);
    let ext = lower.rsplit('.').next().unwrap_or("");
    if ext.eq_ignore_ascii_case("cgf") || ext.eq_ignore_ascii_case("cga") {
        Some(ModelKind::Static)
    } else if ext.eq_ignore_ascii_case("skin") || ext.eq_ignore_ascii_case("chr") {
        Some(ModelKind::Rigged)
    } else if ext.eq_ignore_ascii_case("cdf") {
        Some(ModelKind::Character)
    } else {
        None
    }
}

/// Companion extensions staged beside a model when present
/// (same stem, same folder). `.cgfm` / `.skina` are the KCD2
/// pair the ROADMAP names; `.cgam` / `.skinm` are the same
/// idea for `.cga` / `.skin` in other CryEngine games.
const COMPANION_EXTS: &[&str] = &["cgfm", "cgam", "skina", "skinm"];

/// Whether `inner` is a model companion (staged, never a
/// standalone export).
#[must_use]
pub fn is_model_companion(inner: &str) -> bool {
    let name = inner.rsplit(['/', '\\']).next().unwrap_or(inner);
    let ext = name.rsplit('.').next().unwrap_or("");
    COMPANION_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e))
}

/// Where staged bytes come from: a pak/loose file index, an
/// in-memory map (carried entries, tests), or anything else
/// that can answer "bytes for this inner path" and "what
/// lives in this folder". Lookups are case-insensitive (game
/// paths are authored in mixed case and paks preserve it);
/// the returned inner path is the source's own spelling.
pub trait ModelSource {
    /// Bytes for `inner`, with the source's spelling of the
    /// path, or `None` when absent/unreadable.
    fn read(&self, inner: &str) -> Option<(String, Vec<u8>)>;
    /// Inner paths directly inside `folder` (`""` = root),
    /// any order; the caller sorts what it shows.
    fn folder_inners(&self, folder: &str) -> Vec<String>;
}

/// In-memory [`ModelSource`]: carried pak entries from a full
/// mod load, synthetic test fixtures, CLI loose scans.
#[derive(Debug, Default)]
pub struct MapModelSource {
    /// lowercased inner -> (source spelling, bytes)
    entries: HashMap<String, (String, Vec<u8>)>,
}

impl MapModelSource {
    #[must_use]
    pub fn new() -> Self {
        MapModelSource::default()
    }

    /// Add one entry; a later add of the same inner path
    /// (case-insensitively) replaces the earlier one, so a
    /// caller layering loose-over-pak adds loose last.
    pub fn insert(&mut self, inner: impl Into<String>, bytes: Vec<u8>) {
        let inner = inner.into().replace('\\', "/");
        self.entries
            .insert(inner.to_ascii_lowercase(), (inner, bytes));
    }

    /// Source from a mod's carried pak entries (the bytes a
    /// full load holds for entries no pool represents —
    /// models, materials and textures among them).
    #[must_use]
    pub fn from_carried(carried: &[crate::model::CarriedEntry]) -> Self {
        let mut source = MapModelSource::new();
        for entry in carried {
            source.insert(entry.inner().to_owned(), entry.data.to_vec());
        }
        source
    }
}

impl ModelSource for MapModelSource {
    fn read(&self, inner: &str) -> Option<(String, Vec<u8>)> {
        self.entries
            .get(&inner.replace('\\', "/").to_ascii_lowercase())
            .cloned()
    }
    fn folder_inners(&self, folder: &str) -> Vec<String> {
        self.entries
            .values()
            .map(|(inner, _)| inner.clone())
            .filter(|inner| folder_of(inner).eq_ignore_ascii_case(folder))
            .collect()
    }
}

/// [`ModelSource`] over a Browser file index (pak entries +
/// loose files). Lookup is by a hash of the lowercased inner
/// path built once per export, so a ~1M-row base-game index
/// costs one pass and no per-row string clones; loose files
/// win over pak entries for the same inner path (the loose
/// override is what the game would load).
#[derive(Debug)]
pub struct IndexedModelSource<'a> {
    entries: &'a [crate::files::IndexedFile],
    by_hash: HashMap<u64, Vec<usize>>,
}

impl<'a> IndexedModelSource<'a> {
    #[must_use]
    pub fn new(entries: &'a [crate::files::IndexedFile]) -> Self {
        let mut by_hash: HashMap<u64, Vec<usize>> = HashMap::new();
        // Loose first, so `read` finds the override before
        // the pak entry it shadows.
        for pass in 0..2 {
            for (i, entry) in entries.iter().enumerate() {
                if (entry.loose.is_some()) == (pass == 0) {
                    by_hash.entry(inner_hash(&entry.inner)).or_default().push(i);
                }
            }
        }
        IndexedModelSource { entries, by_hash }
    }
}

fn inner_hash(inner: &str) -> u64 {
    // FNV-1a over the ASCII-lowercased, slash-normalized
    // path, computed without allocating the lowered copy.
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in inner.bytes() {
        let byte = if byte == b'\\' {
            b'/'
        } else {
            byte.to_ascii_lowercase()
        };
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

impl ModelSource for IndexedModelSource<'_> {
    fn read(&self, inner: &str) -> Option<(String, Vec<u8>)> {
        let want = inner.replace('\\', "/");
        for &i in self.by_hash.get(&inner_hash(&want))? {
            let entry = &self.entries[i];
            if entry.inner.eq_ignore_ascii_case(&want) {
                return crate::files::read_indexed(entry)
                    .ok()
                    .map(|bytes| (entry.inner.clone(), bytes));
            }
        }
        None
    }
    fn folder_inners(&self, folder: &str) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| folder_of(&entry.inner).eq_ignore_ascii_case(folder))
            .map(|entry| entry.inner.clone())
            .collect()
    }
}

/// Folder part of an inner path (`""` at the root).
#[must_use]
pub fn folder_of(inner: &str) -> &str {
    match inner.rfind(['/', '\\']) {
        Some(i) => &inner[..i],
        None => "",
    }
}

fn file_name_of(inner: &str) -> &str {
    inner.rsplit(['/', '\\']).next().unwrap_or(inner)
}

fn stem_of(inner: &str) -> &str {
    let name = file_name_of(inner);
    match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

fn join_inner(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

/// Embedded material name from a model file, when it carries
/// one. CryEngine chunked files (`CrCh`) hold it in a
/// MtlName chunk (type `0x1012` in the chunk table the
/// `.skin` parser already walks); the payload is a
/// NUL-padded name/path string. That chunk id is from the
/// format references, not yet verified on a real KCD2 model
/// (🖥️), so a second, conservative pass looks for a
/// printable path string ending in `.mtl` anywhere in the
/// file — a material reference is the only thing shaped
/// like that in a geometry file. `None` = no embedded name
/// found; resolution falls back to folder heuristics.
#[must_use]
pub fn embedded_material_name(model_bytes: &[u8]) -> Option<String> {
    const CHUNK_MTL_NAME: i16 = 0x1012;
    if let Some(chunks) = chunk_table(model_bytes) {
        for (chunk_type, payload) in &chunks {
            if *chunk_type == CHUNK_MTL_NAME
                && let Some(name) = printable_name(payload)
            {
                return Some(name);
            }
        }
    }
    // Fallback: a `.mtl` path string anywhere in the file.
    printable_runs(model_bytes)
        .into_iter()
        .find(|run| crate::util::ends_with_ignore_case(run, ".mtl") && run.len() > 4)
}

/// (chunk type, payload) pairs from a `CrCh` chunk table,
/// bounded and corrupt-tolerant: any inconsistency is
/// `None`, never a panic or a huge allocation.
fn chunk_table(data: &[u8]) -> Option<Vec<(i16, &[u8])>> {
    chunk_table_full(data).map(|chunks| {
        chunks
            .into_iter()
            .map(|chunk| (chunk.chunk_type, chunk.payload))
            .collect()
    })
}

/// One `CrCh` chunk with its table identity (the mesh
/// header references sibling chunks by id, which is how a
/// UV chunk is proven to belong to the mesh).
struct Chunk<'a> {
    chunk_type: i16,
    id: i32,
    payload: &'a [u8],
}

fn chunk_table_full(data: &[u8]) -> Option<Vec<Chunk<'_>>> {
    if data.len() < 16 || &data[..4] != b"CrCh" {
        return None;
    }
    let read_i32 = |at: usize| -> Option<i32> {
        data.get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map(i32::from_le_bytes)
    };
    let count = read_i32(8)?;
    let table_offset = read_i32(12)?;
    if !(0..=100_000).contains(&count) || table_offset < 0 {
        return None;
    }
    let mut chunks = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        let at = table_offset as usize + i * 16;
        let chunk_type = i16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?);
        let id = read_i32(at + 4)?;
        let size = read_i32(at + 8)?;
        let offset = read_i32(at + 12)?;
        if size < 0 || offset < 0 {
            return None;
        }
        let payload = data.get(offset as usize..offset as usize + size as usize)?;
        chunks.push(Chunk {
            chunk_type,
            id,
            payload,
        });
    }
    Some(chunks)
}

/// Printable ASCII runs (path-shaped characters only) of at
/// least 5 bytes, in file order, capped so a pathological
/// file cannot make this quadratic or unbounded.
fn printable_runs(data: &[u8]) -> Vec<String> {
    const MAX_RUNS: usize = 4096;
    let mut runs = Vec::new();
    let mut start: Option<usize> = None;
    for (i, &byte) in data.iter().enumerate() {
        let printable = byte.is_ascii_graphic() || byte == b' ';
        match (start, printable) {
            (None, true) => start = Some(i),
            (Some(s), false) => {
                if i - s >= 5 {
                    if let Ok(text) = std::str::from_utf8(&data[s..i]) {
                        runs.push(text.trim().to_owned());
                    }
                    if runs.len() >= MAX_RUNS {
                        return runs;
                    }
                }
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start
        && data.len() - s >= 5
        && let Ok(text) = std::str::from_utf8(&data[s..])
    {
        runs.push(text.trim().to_owned());
    }
    runs
}

/// A material name/path out of a MtlName payload: the first
/// printable run that looks like a name or path (no spaces,
/// path characters only), trimmed of padding.
fn printable_name(payload: &[u8]) -> Option<String> {
    printable_runs(payload).into_iter().find(|run| {
        run.len() >= 2
            && run.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'/' | b'\\' | b'.' | b'_' | b'-')
            })
    })
}

/// How the `.mtl` for a model was resolved, for the report
/// (and so a wrong pick is explainable, not magic).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialHow {
    /// The model's embedded material name pointed at it.
    EmbeddedName,
    /// Same stem as the model, same folder.
    SameStem,
    /// The only `.mtl` in the model's folder.
    OnlyInFolder,
    /// A `.cdf` attachment's `Material` attribute named it.
    AttachmentMaterial,
}

impl MaterialHow {
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            MaterialHow::EmbeddedName => "embedded material name",
            MaterialHow::SameStem => "same stem as the model",
            MaterialHow::OnlyInFolder => "only .mtl in the model folder",
            MaterialHow::AttachmentMaterial => ".cdf attachment Material",
        }
    }
}

/// A resolved material: source spelling, bytes, and how.
#[derive(Debug, Clone)]
pub struct ResolvedMaterial {
    pub inner: String,
    pub bytes: Vec<u8>,
    pub how: MaterialHow,
}

/// Resolve a model's `.mtl`: embedded name first (as a path,
/// then in the model's folder, with/without `.mtl`), then
/// same-stem in the model's folder, then the folder's only
/// `.mtl`. `Err` names what was searched and not found (or
/// the ambiguous folder candidates) — a missing material is
/// a named warning for the caller, never a silent default.
pub fn resolve_material(
    source: &dyn ModelSource,
    model_inner: &str,
    model_bytes: &[u8],
) -> std::result::Result<ResolvedMaterial, String> {
    resolve_material_named(source, model_inner, model_bytes, None)
}

/// [`resolve_material`] with an explicit material name
/// (a `.cdf` attachment's `Material`) taking the embedded
/// name's place in the search order.
pub fn resolve_material_named(
    source: &dyn ModelSource,
    model_inner: &str,
    model_bytes: &[u8],
    named: Option<&str>,
) -> std::result::Result<ResolvedMaterial, String> {
    let folder = folder_of(model_inner);
    let embedded = named
        .map(str::to_owned)
        .or_else(|| embedded_material_name(model_bytes));
    let named_how = if named.is_some() {
        MaterialHow::AttachmentMaterial
    } else {
        MaterialHow::EmbeddedName
    };
    if let Some(name) = &embedded {
        let normalized = name.replace('\\', "/");
        let normalized = normalized.trim_start_matches('/');
        let mut candidates = vec![normalized.to_owned()];
        if !crate::util::ends_with_ignore_case(normalized, ".mtl") {
            candidates.push(format!("{normalized}.mtl"));
        }
        // Bare name / relative path: also try the model folder.
        let base = file_name_of(normalized).to_owned();
        candidates.push(join_inner(folder, &base));
        if !crate::util::ends_with_ignore_case(&base, ".mtl") {
            candidates.push(join_inner(folder, &format!("{base}.mtl")));
        }
        candidates.push(join_inner(folder, normalized));
        let mut seen = HashSet::new();
        for candidate in candidates {
            if seen.insert(candidate.to_ascii_lowercase())
                && let Some((inner, bytes)) = source.read(&candidate)
            {
                return Ok(ResolvedMaterial {
                    inner,
                    bytes,
                    how: named_how,
                });
            }
        }
    }
    let same_stem = join_inner(folder, &format!("{}.mtl", stem_of(model_inner)));
    if let Some((inner, bytes)) = source.read(&same_stem) {
        return Ok(ResolvedMaterial {
            inner,
            bytes,
            how: MaterialHow::SameStem,
        });
    }
    let mut folder_mtls: Vec<String> = source
        .folder_inners(folder)
        .into_iter()
        .filter(|inner| crate::util::ends_with_ignore_case(inner, ".mtl"))
        .collect();
    folder_mtls.sort_by_key(|inner| inner.to_ascii_lowercase());
    folder_mtls.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    match folder_mtls.len() {
        1 => {
            let candidate = folder_mtls.remove(0);
            match source.read(&candidate) {
                Some((inner, bytes)) => Ok(ResolvedMaterial {
                    inner,
                    bytes,
                    how: MaterialHow::OnlyInFolder,
                }),
                None => Err(format!("material {candidate} listed but unreadable")),
            }
        }
        0 => Err(match &embedded {
            Some(name) => format!(
                "no .mtl found: material name '{name}' did not resolve, \
                 no same-stem {same_stem}, no .mtl in the model folder"
            ),
            None => format!(
                "no .mtl found: no embedded material name, no same-stem \
                 {same_stem}, no .mtl in the model folder"
            ),
        }),
        _ => Err(format!(
            "no .mtl chosen: {} .mtl files in the model folder and none \
             matches the embedded name or model stem ({})",
            folder_mtls.len(),
            folder_mtls.join(", ")
        )),
    }
}

/// External tools ModForge invokes (never bundles).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    /// Cryengine Converter (`cgf-converter` / the KCD2
    /// Blender Toolkit's `KCD2-Convertor` build).
    Converter,
    Blender,
    /// Official Warhorse `rc.exe` (KCD2 Modding Tools),
    /// detect-never-redistribute (stage 3 compile).
    Rc,
}

impl ToolKind {
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            ToolKind::Converter => "Cryengine Converter",
            ToolKind::Blender => "Blender",
            ToolKind::Rc => "rc.exe (KCD2 Modding Tools)",
        }
    }
    /// Setting key naming the configured path, for errors
    /// that tell the user where to fix it.
    #[must_use]
    pub const fn setting_key(self) -> &'static str {
        match self {
            ToolKind::Converter => "converterPath",
            ToolKind::Blender => "blenderPath",
            ToolKind::Rc => "rcPath",
        }
    }
}

/// Where tool discovery looks, in order: the configured
/// path, the tools folders (bounded walk, so a dropped-in
/// KCD2 Blender Toolkit folder is found), then `PATH` names,
/// then well-known install locations. Fields are explicit
/// so tests never depend on the host machine.
#[derive(Debug, Clone, Default)]
pub struct ToolDiscovery {
    /// Configured path setting (file, or folder containing
    /// the tool). Set-but-missing is an error naming it,
    /// never a silent fall-through to a different binary.
    pub configured: Option<PathBuf>,
    /// Tools folders walked (depth-bounded) for the tool.
    pub tools_dirs: Vec<PathBuf>,
    /// `PATH` value to search; `None` = the process `PATH`.
    pub path_var: Option<std::ffi::OsString>,
}

impl ToolDiscovery {
    /// Discovery for the running app: configured setting,
    /// `<config>/tools`, `<exe dir>/tools` and the exe dir
    /// itself, then `PATH`.
    #[must_use]
    pub fn for_app(configured: &str, config_dir: &Path) -> Self {
        let mut tools_dirs = vec![config_dir.join("tools")];
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            tools_dirs.push(dir.join("tools"));
            tools_dirs.push(dir.to_path_buf());
        }
        ToolDiscovery {
            configured: (!configured.trim().is_empty()).then(|| PathBuf::from(configured.trim())),
            tools_dirs,
            path_var: None,
        }
    }
}

/// Executable file names for a tool on `os`
/// (`std::env::consts::OS` spelling). Windows names carry
/// `.exe`; the bare names are also tried there because a
/// `PATH` entry may resolve them via `PATHEXT` in a shell —
/// we spawn directly, so the `.exe` forms come first.
#[must_use]
pub fn tool_file_names(kind: ToolKind, os: &str) -> Vec<&'static str> {
    match (kind, os) {
        (ToolKind::Converter, "windows") => vec![
            "cgf-converter.exe",
            "KCD2-Convertor.exe",
            "KCD2-Converter.exe",
            "CryengineConverter.exe",
            "cgf_converter.exe",
        ],
        (ToolKind::Converter, _) => vec![
            "cgf-converter",
            "KCD2-Convertor",
            "KCD2-Converter",
            "CryengineConverter",
            "cgf_converter",
        ],
        (ToolKind::Blender, "windows") => vec!["blender.exe"],
        (ToolKind::Blender, _) => vec!["blender"],
        // rc is a Windows binary on every OS; off Windows
        // it is only ever run through explicit Wine.
        (ToolKind::Rc, _) => vec!["rc.exe", "rc"],
    }
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Bounded walk of `dir` (depth 3, sorted for determinism)
/// for a file named one of `names`. This is the KCD2
/// Blender Toolkit detect-only path: the toolkit folder
/// dropped into a tools folder yields its converter; the
/// toolkit itself is never copied or invoked as an add-on.
fn find_in_tools_dir(dir: &Path, names: &[&str], depth: usize) -> Option<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    entries.sort();
    for path in &entries {
        if path.is_file()
            && path
                .file_name()
                .is_some_and(|n| names.iter().any(|want| n.eq_ignore_ascii_case(want)))
            && is_executable_file(path)
        {
            return Some(path.clone());
        }
    }
    if depth == 0 {
        return None;
    }
    for path in &entries {
        if path.is_dir()
            && let Some(found) = find_in_tools_dir(path, names, depth - 1)
        {
            return Some(found);
        }
    }
    None
}

/// Well-known install locations checked after `PATH`
/// (Blender's installers do not put it on `PATH` on
/// Windows/macOS). Converter has none: it is a loose binary
/// the user places, which the tools folders cover.
fn well_known_locations(kind: ToolKind, os: &str) -> Vec<PathBuf> {
    match (kind, os) {
        (ToolKind::Blender, "macos") => {
            vec![PathBuf::from(
                "/Applications/Blender.app/Contents/MacOS/Blender",
            )]
        }
        (ToolKind::Blender, "windows") => {
            // C:\Program Files\Blender Foundation\Blender <ver>\blender.exe,
            // newest version folder first.
            let mut out = Vec::new();
            for var in ["ProgramFiles", "ProgramFiles(x86)"] {
                if let Some(root) = std::env::var_os(var) {
                    let foundation = PathBuf::from(root).join("Blender Foundation");
                    let mut versions: Vec<PathBuf> = std::fs::read_dir(&foundation)
                        .map(|rd| {
                            rd.filter_map(|e| e.ok().map(|e| e.path()))
                                .filter(|p| p.is_dir())
                                .collect()
                        })
                        .unwrap_or_default();
                    versions.sort();
                    versions.reverse();
                    out.extend(versions.into_iter().map(|d| d.join("blender.exe")));
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

/// Find a tool or explain exactly where it was looked for.
/// A configured path that does not resolve is an error
/// naming it and the setting, not a fallback.
pub fn discover_tool(kind: ToolKind, discovery: &ToolDiscovery) -> Result<PathBuf> {
    discover_tool_for(kind, discovery, std::env::consts::OS)
}

/// [`discover_tool`] with the OS spelled out (tests cover
/// the Windows/macOS name traps on any host).
pub fn discover_tool_for(kind: ToolKind, discovery: &ToolDiscovery, os: &str) -> Result<PathBuf> {
    let names = tool_file_names(kind, os);
    if let Some(configured) = &discovery.configured {
        if is_executable_file(configured) {
            return Ok(configured.clone());
        }
        if configured.is_dir()
            && let Some(found) = find_in_tools_dir(configured, &names, 3)
        {
            return Ok(found);
        }
        return Err(Error::msg(format!(
            "configured {} path {} is not an executable file or a folder \
             containing one ({}); fix it in Settings ({}) or clear it to \
             auto-discover",
            kind.describe(),
            configured.display(),
            names.join(", "),
            kind.setting_key()
        )));
    }
    for dir in &discovery.tools_dirs {
        if let Some(found) = find_in_tools_dir(dir, &names, 3) {
            return Ok(found);
        }
    }
    let path_var = discovery
        .path_var
        .clone()
        .or_else(|| std::env::var_os("PATH"));
    if let Some(path_var) = path_var {
        for dir in std::env::split_paths(&path_var) {
            for name in &names {
                let candidate = dir.join(name);
                if is_executable_file(&candidate) {
                    return Ok(candidate);
                }
            }
        }
    }
    for candidate in well_known_locations(kind, os) {
        if is_executable_file(&candidate) {
            return Ok(candidate);
        }
    }
    Err(Error::msg(format!(
        "{} not found: looked in the tools folder(s) ({}) and on PATH for {}; \
         install it or set its path in Settings ({})",
        kind.describe(),
        if discovery.tools_dirs.is_empty() {
            "none".to_owned()
        } else {
            discovery
                .tools_dirs
                .iter()
                .map(|d| d.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        },
        names.join(", "),
        kind.setting_key()
    )))
}

/// Captured result of a bounded subprocess run.
#[derive(Debug, Clone)]
pub struct ProcessOutput {
    /// Exit code, `None` when killed (timeout/signal).
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

impl ProcessOutput {
    #[must_use]
    pub fn success(&self) -> bool {
        !self.timed_out && self.status == Some(0)
    }
    /// Combined output tail for error messages (bounded).
    #[must_use]
    pub fn output_tail(&self, max_chars: usize) -> String {
        let combined = format!("{}{}", self.stdout, self.stderr);
        let trimmed = combined.trim();
        if trimmed.chars().count() <= max_chars {
            return trimmed.to_owned();
        }
        let tail: String = trimmed
            .chars()
            .skip(trimmed.chars().count() - max_chars)
            .collect();
        format!("…{tail}")
    }
}

const CAPTURE_CAP: usize = 1024 * 1024;

fn spawn_reader<R: std::io::Read + Send + 'static>(
    mut reader: R,
) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    // Keep the first CAPTURE_CAP bytes, drain
                    // the rest so the child never blocks on a
                    // full pipe; memory stays bounded however
                    // chatty the converter is.
                    if kept.len() < CAPTURE_CAP {
                        let take = (CAPTURE_CAP - kept.len()).min(n);
                        kept.extend_from_slice(&buf[..take]);
                    }
                }
            }
        }
        String::from_utf8_lossy(&kept).into_owned()
    })
}

/// Run `program args…` in `cwd` with no shell, captured
/// output and a hard timeout (killed on expiry). Spawn
/// failure (missing/not executable) is an error naming the
/// program; a non-zero exit is data for the caller.
pub fn run_bounded(
    program: &Path,
    args: &[std::ffi::OsString],
    cwd: &Path,
    timeout: Duration,
) -> Result<ProcessOutput> {
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW: no console flash over the GUI.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .map_err(|e| Error::msg(format!("could not run {}: {e}", program.display())))?;
    let stdout = child.stdout.take().map(spawn_reader);
    let stderr = child.stderr.take().map(spawn_reader);
    let deadline = std::time::Instant::now() + timeout;
    let (status, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(status)) => break (status.code(), false),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break (None, true);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                return Err(Error::msg(format!(
                    "waiting for {} failed: {e}",
                    program.display()
                )));
            }
        }
    };
    let join = |handle: Option<std::thread::JoinHandle<String>>| {
        handle.and_then(|h| h.join().ok()).unwrap_or_default()
    };
    Ok(ProcessOutput {
        status,
        stdout: join(stdout),
        stderr: join(stderr),
        timed_out,
    })
}

/// Facts from a validated GLB header/JSON chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlbInfo {
    /// Binary container version (2 for glTF 2.0).
    pub version: u32,
    /// `asset.version` from the JSON chunk.
    pub asset_version: String,
    /// `asset.generator`, when the converter wrote one.
    pub generator: Option<String>,
    /// Mesh count in the JSON chunk (0 = geometry-less,
    /// which the caller warns about rather than celebrates).
    pub meshes: usize,
}

/// Validate GLB bytes before reporting success: magic,
/// container version, declared length vs actual, chunk
/// framing, and a parseable JSON chunk declaring glTF 2.x.
/// A converter that exits 0 but writes garbage/truncated
/// output fails here with the specific defect named.
pub fn validate_glb(bytes: &[u8]) -> Result<GlbInfo> {
    let bad = |detail: String| Error::msg(format!("converter output is not a valid GLB: {detail}"));
    if bytes.len() < 20 {
        return Err(bad(format!("only {} byte(s)", bytes.len())));
    }
    if &bytes[..4] != b"glTF" {
        return Err(bad("bad magic (not 'glTF')".into()));
    }
    let read_u32 = |at: usize| -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().expect("length checked above"))
    };
    let version = read_u32(4);
    if version != 2 {
        return Err(bad(format!("container version {version}, expected 2")));
    }
    let declared = read_u32(8) as usize;
    if declared != bytes.len() {
        return Err(bad(format!(
            "declared length {declared} but file is {} bytes (truncated or padded)",
            bytes.len()
        )));
    }
    // Chunk framing: [length u32][type u32][payload], first
    // chunk must be JSON, every chunk inside the file.
    let mut offset = 12usize;
    let mut json: Option<&[u8]> = None;
    while offset < bytes.len() {
        if offset + 8 > bytes.len() {
            return Err(bad("chunk header runs past end of file".into()));
        }
        let chunk_len = read_u32(offset) as usize;
        let chunk_type = &bytes[offset + 4..offset + 8];
        let payload_start = offset + 8;
        let payload_end = payload_start
            .checked_add(chunk_len)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| bad("chunk runs past end of file".into()))?;
        if json.is_none() {
            if chunk_type != b"JSON" {
                return Err(bad("first chunk is not JSON".into()));
            }
            json = Some(&bytes[payload_start..payload_end]);
        }
        offset = payload_end;
    }
    let json = json.ok_or_else(|| bad("no JSON chunk".into()))?;
    let value: serde_json::Value =
        serde_json::from_slice(json).map_err(|e| bad(format!("JSON chunk does not parse: {e}")))?;
    let asset_version = value
        .get("asset")
        .and_then(|a| a.get("version"))
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| bad("JSON chunk has no asset.version".into()))?
        .to_owned();
    if !asset_version.starts_with('2') {
        return Err(bad(format!(
            "asset.version {asset_version}, expected glTF 2.x"
        )));
    }
    Ok(GlbInfo {
        version,
        asset_version,
        generator: value
            .get("asset")
            .and_then(|a| a.get("generator"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        meshes: value
            .get("meshes")
            .and_then(serde_json::Value::as_array)
            .map_or(0, Vec::len),
    })
}

/// Options for one GLB export.
#[derive(Debug, Clone)]
pub struct ExportOptions {
    /// Discovered/configured converter executable.
    pub converter: PathBuf,
    /// Hard converter timeout.
    pub timeout: Duration,
    /// The caller confirmed overwriting `output` (GUI
    /// confirm / CLI `--overwrite`); without it an existing
    /// output is refused before anything runs.
    pub overwrite: bool,
    /// Parent for the staging folder; `None` = system temp.
    pub staging_parent: Option<PathBuf>,
}

impl ExportOptions {
    #[must_use]
    pub const fn new(converter: PathBuf) -> Self {
        ExportOptions {
            converter,
            timeout: Duration::from_secs(300),
            overwrite: false,
            staging_parent: None,
        }
    }
}

/// How a rigged export's skeleton was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkeletonHow {
    /// The `.cdf` `<Model File>` reference.
    CdfModel,
    /// A `.chr` path string embedded in the `.skin`.
    EmbeddedPath,
    /// Same stem `.chr` beside the `.skin`.
    SameStem,
    /// A `.cdf` in the folder referencing this `.skin`;
    /// its `<Model>` is the skeleton.
    CharacterDefinition,
    /// The only `.chr` in the model's folder.
    OnlyInFolder,
    /// The model is its own skeleton (`.chr`).
    Itself,
}

impl SkeletonHow {
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            SkeletonHow::CdfModel => ".cdf Model reference",
            SkeletonHow::EmbeddedPath => "embedded .chr path",
            SkeletonHow::SameStem => "same-stem .chr",
            SkeletonHow::CharacterDefinition => ".cdf in the model folder",
            SkeletonHow::OnlyInFolder => "only .chr in the model folder",
            SkeletonHow::Itself => "the model itself (.chr)",
        }
    }
}

/// What happened to a part's UVs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UvOutcome {
    /// Static part: no UV injection attempted.
    NotApplicable,
    /// The converter's GLB already carried `TEXCOORD_0`.
    AlreadyPresent,
    /// Missing UVs injected from the `.skin` chunk data
    /// (vertex count proven to match the GLB primitive).
    Injected { vertices: usize },
    /// UVs could not be proven from the chunk data / GLB
    /// shape; the reason is also in the report warnings.
    Unproven,
}

/// One converted part of an export (the only part for
/// static/rigged single models, one per `CA_SKIN`
/// attachment for a `.cdf` character).
#[derive(Debug, Clone)]
pub struct ExportedPart {
    /// Attachment `AName` for character parts, else the
    /// model stem.
    pub name: String,
    pub model_inner: String,
    pub output: PathBuf,
    pub material: Option<(String, MaterialHow)>,
    pub glb: GlbInfo,
    pub uv: UvOutcome,
}

/// What one export did, for the GUI toast/modal and CLI.
#[derive(Debug, Clone)]
pub struct ExportReport {
    /// The GLB file, or for a `.cdf` character the folder
    /// holding the part GLBs + import script.
    pub output: PathBuf,
    pub model_inner: String,
    pub kind: ModelKind,
    /// Resolved material inner path + how, when one was
    /// found (single-model exports; character parts carry
    /// theirs per part).
    pub material: Option<(String, MaterialHow)>,
    /// Inner paths staged beside the model (companions,
    /// skeleton, material(s), textures), sorted.
    pub staged: Vec<String>,
    /// Texture references no source entry satisfied, named.
    pub missing_textures: Vec<String>,
    pub warnings: Vec<String>,
    /// First/only part's GLB facts (totals are per part).
    pub glb: GlbInfo,
    pub parts: Vec<ExportedPart>,
    /// Resolved skeleton inner path + how, for rigged and
    /// character exports.
    pub skeleton: Option<(String, SkeletonHow)>,
    /// Generated Blender import script written beside the
    /// output (rigged/character exports; explicit, never
    /// installed into Blender's config).
    pub blender_script: Option<PathBuf>,
    /// Converter output tail (for the log/report).
    pub converter_output: String,
}

/// Staging folder that removes itself on drop, success or
/// failure — staging must clean up after itself and never
/// leak model/texture copies into temp.
#[derive(Debug)]
struct StagingDir {
    path: PathBuf,
}

impl StagingDir {
    fn create(parent: Option<&Path>) -> Result<Self> {
        let parent = parent.map_or_else(std::env::temp_dir, Path::to_path_buf);
        for _ in 0..16 {
            let path = parent.join(format!(
                "modforge-model-{}-{}",
                std::process::id(),
                crate::util::random_string(10)
            ));
            // create_dir, not create_dir_all: AlreadyExists
            // is the uniqueness check for the staging name.
            #[allow(clippy::create_dir, reason = "AlreadyExists is the uniqueness check")]
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(StagingDir { path }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        Err(Error::msg("could not create a unique staging folder"))
    }
    /// Write `bytes` at staging-relative inner path,
    /// refusing anything that would escape the staging root.
    fn write_inner(&self, inner: &str, bytes: &[u8]) -> Result<PathBuf> {
        let safe = safe_inner_path(inner)?;
        let path = self.path.join(&safe);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, bytes)?;
        Ok(path)
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Inner path → staging-relative path, or an error for
/// absolute/`..`/drive shapes (a hostile pak entry name must
/// not write outside staging).
fn safe_inner_path(inner: &str) -> Result<PathBuf> {
    let normalized = inner.replace('\\', "/");
    let mut out = PathBuf::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return Err(Error::UnsafePath {
                name: inner.to_owned(),
            });
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        return Err(Error::UnsafePath {
            name: inner.to_owned(),
        });
    }
    Ok(out)
}

/// One converter run's result, before the caller writes
/// it anywhere (character parts convert several).
struct Converted {
    glb_bytes: Vec<u8>,
    glb: GlbInfo,
    material: Option<(String, MaterialHow)>,
    staged: Vec<String>,
    missing_textures: Vec<String>,
    warnings: Vec<String>,
    converter_output: String,
}

/// Stage one model (+ companions, `extra_stage` skeleton /
/// `.cdf` bytes, material, textures) and run the converter
/// on it — the stage-1 pipeline every part goes through.
#[allow(
    clippy::too_many_arguments,
    reason = "one staging request, spelled out"
)]
fn convert_one(
    source: &dyn ModelSource,
    model_inner: &str,
    model_bytes: &[u8],
    material_name: Option<&str>,
    extra_stage: &[(String, Vec<u8>)],
    options: &ExportOptions,
) -> Result<Converted> {
    let staging = StagingDir::create(options.staging_parent.as_deref())?;
    let mut staged: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let model_path = staging.write_inner(model_inner, model_bytes)?;
    staged.push(model_inner.to_owned());
    for (inner, bytes) in extra_stage {
        if staged.iter().any(|s| s.eq_ignore_ascii_case(inner)) {
            continue;
        }
        staging.write_inner(inner, bytes)?;
        staged.push(inner.clone());
    }
    // Companions beside the model and beside every staged
    // extra (the skeleton's `.skina` rides with it), same stem.
    let mut companion_bases: Vec<String> = vec![model_inner.to_owned()];
    companion_bases.extend(extra_stage.iter().map(|(inner, _)| inner.clone()));
    for base in &companion_bases {
        let folder = folder_of(base);
        let stem = stem_of(base);
        for ext in COMPANION_EXTS {
            let candidate = join_inner(folder, &format!("{stem}.{ext}"));
            if staged.iter().any(|s| s.eq_ignore_ascii_case(&candidate)) {
                continue;
            }
            if let Some((inner, bytes)) = source.read(&candidate) {
                staging.write_inner(&inner, &bytes)?;
                staged.push(inner);
            }
        }
    }
    let folder = folder_of(model_inner).to_owned();
    let stem = stem_of(model_inner).to_owned();

    // Material + its textures (MaterialRef chain included).
    let mut material: Option<(String, MaterialHow)> = None;
    let mut material_path: Option<PathBuf> = None;
    let mut missing_textures: Vec<String> = Vec::new();
    match resolve_material_named(source, model_inner, model_bytes, material_name) {
        Ok(resolved) => {
            material_path = Some(staging.write_inner(&resolved.inner, &resolved.bytes)?);
            staged.push(resolved.inner.clone());
            material = Some((resolved.inner.clone(), resolved.how));
            stage_material_textures(
                source,
                &staging,
                &resolved,
                &mut staged,
                &mut missing_textures,
                &mut warnings,
            );
        }
        Err(why) => warnings.push(format!(
            "{why}; converting without a material (converter default materials)"
        )),
    }
    // Same-folder .mtl candidates also staged: the
    // converter's own heuristics run against the staging
    // tree, and a candidate we did not pick may be the one
    // it wants. Capped; folder materials are small.
    let mut folder_mtls: Vec<String> = source
        .folder_inners(&folder)
        .into_iter()
        .filter(|inner| crate::util::ends_with_ignore_case(inner, ".mtl"))
        .collect();
    folder_mtls.sort_by_key(|inner| inner.to_ascii_lowercase());
    folder_mtls.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    for inner in folder_mtls.into_iter().take(64) {
        if staged.iter().any(|s| s.eq_ignore_ascii_case(&inner)) {
            continue;
        }
        if let Some((found, bytes)) = source.read(&inner) {
            staging.write_inner(&found, &bytes)?;
            staged.push(found);
        }
    }

    let mut args: Vec<std::ffi::OsString> = vec![
        model_path.into_os_string(),
        "-glb".into(),
        "-objectdir".into(),
        staging.path.clone().into_os_string(),
        "-embedtextures".into(),
    ];
    if let Some(material_path) = &material_path {
        args.push("-material".into());
        args.push(material_path.clone().into_os_string());
    }
    let run = run_bounded(&options.converter, &args, &staging.path, options.timeout)?;
    if run.timed_out {
        return Err(Error::msg(format!(
            "Cryengine Converter timed out after {}s and was killed; output: {}",
            options.timeout.as_secs(),
            run.output_tail(600)
        )));
    }
    if !run.success() {
        return Err(Error::msg(format!(
            "Cryengine Converter failed (exit {}): {}",
            run.status
                .map_or_else(|| "signal".into(), |s| s.to_string()),
            run.output_tail(1200)
        )));
    }
    let produced = find_produced_glb(&staging.path, &stem).ok_or_else(|| {
        Error::msg(format!(
            "Cryengine Converter exited 0 but produced no .glb in staging; output: {}",
            run.output_tail(1200)
        ))
    })?;
    let glb_bytes = std::fs::read(&produced)?;
    let glb = validate_glb(&glb_bytes)?;
    if glb.meshes == 0 {
        warnings.push("GLB contains no meshes (geometry-less output)".to_owned());
    }
    staged.sort_by_key(|inner| inner.to_ascii_lowercase());
    staged.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    missing_textures.sort();
    missing_textures.dedup();
    Ok(Converted {
        glb_bytes,
        glb,
        material,
        staged,
        missing_textures,
        warnings,
        converter_output: run.output_tail(1200),
    })
}

/// Export one model to GLB through the external converter.
///
/// `model_bytes` overrides the source read (carried bytes /
/// a loose file the caller already holds); companions,
/// skeleton, material and textures still resolve through
/// `source`. The converter runs in the staging root with
/// `-glb -objectdir <staging> -embedtextures` and
/// `-material <staged .mtl>` when a material resolved (the
/// flag spelling the ROADMAP pipeline uses); its output
/// `.glb` is located in the staging tree, validated, then
/// written to `output` atomically. Staging is removed on
/// every path.
///
/// Rigged `.skin` / `.chr`: the skeleton is resolved and
/// staged beside the part, missing UVs are injected when
/// provable from the chunk data (else a named warning),
/// and an explicit Blender import script is written beside
/// the GLB. `.cdf`: `output` names a stem — parts land in
/// the sibling folder `<stem>/` (one GLB per `CA_SKIN`
/// attachment) with the import script inside it.
pub fn export_glb(
    source: &dyn ModelSource,
    model_inner: &str,
    model_bytes: Option<Vec<u8>>,
    output: &Path,
    options: &ExportOptions,
) -> Result<ExportReport> {
    let kind = model_kind(model_inner).ok_or_else(|| {
        Error::msg(format!(
            "{model_inner} is not an exportable model (.cgf/.cga/.skin/.chr/.cdf; \
             .cgfm/.skina companions are staged, never exported alone)"
        ))
    })?;
    if !output
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("glb"))
    {
        return Err(Error::msg(format!(
            "GLB output must end in .glb: {}",
            output.display()
        )));
    }
    let (model_inner, model_bytes) = match model_bytes {
        Some(bytes) => (model_inner.replace('\\', "/"), bytes),
        None => source
            .read(model_inner)
            .ok_or_else(|| Error::msg(format!("model {model_inner} not readable in the source")))?,
    };
    match kind {
        ModelKind::Character => {
            rigged::export_character(source, &model_inner, &model_bytes, output, options)
        }
        ModelKind::Static | ModelKind::Rigged => {
            if output.exists() && !options.overwrite {
                return Err(Error::msg(format!(
                    "{} already exists; refusing to overwrite without confirmation",
                    output.display()
                )));
            }
            let mut warnings: Vec<String> = Vec::new();
            let mut extra_stage: Vec<(String, Vec<u8>)> = Vec::new();
            let mut skeleton: Option<(String, SkeletonHow)> = None;
            if kind == ModelKind::Rigged {
                let resolution = resolve_skeleton(source, &model_inner, &model_bytes);
                warnings.extend(resolution.warnings);
                if let Some((inner, bytes, how)) = resolution.found {
                    if !inner.eq_ignore_ascii_case(&model_inner) {
                        extra_stage.push((inner.clone(), bytes));
                    }
                    skeleton = Some((inner, how));
                }
            }
            let mut converted = convert_one(
                source,
                &model_inner,
                &model_bytes,
                None,
                &extra_stage,
                options,
            )?;
            warnings.append(&mut converted.warnings);
            let uv = if kind == ModelKind::Rigged {
                let (bytes, outcome, warning) = inject_skin_uvs(&converted.glb_bytes, &model_bytes);
                if let Some(warning) = warning {
                    warnings.push(format!("{model_inner}: {warning}"));
                }
                if outcome != UvOutcome::Unproven {
                    converted.glb_bytes = bytes;
                    converted.glb = validate_glb(&converted.glb_bytes)?;
                }
                outcome
            } else {
                UvOutcome::NotApplicable
            };
            // Re-check overwrite at write time: the file may
            // have appeared while the converter ran.
            if output.exists() && !options.overwrite {
                return Err(Error::msg(format!(
                    "{} appeared while converting; refusing to overwrite without confirmation",
                    output.display()
                )));
            }
            crate::util::write_atomic(output, &converted.glb_bytes)?;
            let blender_script = if kind == ModelKind::Rigged {
                let file_name = output.file_name().map_or_else(
                    || "model.glb".to_owned(),
                    |n| n.to_string_lossy().into_owned(),
                );
                let script = blender_rigged_script(
                    &[file_name],
                    skeleton.as_ref().map(|(inner, _)| inner.as_str()),
                    &warnings,
                );
                let path = output.with_extension("modforge-import.py");
                match rigged::write_generated_script(&path, &script, options.overwrite) {
                    Ok(()) => Some(path),
                    Err(e) => {
                        warnings.push(e.to_string());
                        None
                    }
                }
            } else {
                None
            };
            let part = ExportedPart {
                name: stem_of(&model_inner).to_owned(),
                model_inner: model_inner.clone(),
                output: output.to_path_buf(),
                material: converted.material.clone(),
                glb: converted.glb.clone(),
                uv,
            };
            Ok(ExportReport {
                output: output.to_path_buf(),
                model_inner,
                kind,
                material: converted.material,
                staged: converted.staged,
                missing_textures: converted.missing_textures,
                warnings,
                glb: converted.glb,
                parts: vec![part],
                skeleton,
                blender_script,
                converter_output: converted.converter_output,
            })
        }
    }
}

/// Locate the converter's `.glb` in the staging tree: the
/// model-stem match first, else the only `.glb`, else the
/// newest. Converter versions differ on output placement
/// (beside the model vs cwd), so this searches rather than
/// assuming one spelling.
fn find_produced_glb(root: &Path, stem: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for entry in rd.filter_map(std::result::Result::ok) {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("glb"))
                {
                    found.push(path);
                }
            }
        }
    }
    found.sort();
    if let Some(exact) = found.iter().find(|p| {
        p.file_stem()
            .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(stem))
    }) {
        return Some(exact.clone());
    }
    match found.len() {
        0 => None,
        1 => found.into_iter().next(),
        _ => found.into_iter().max_by_key(|p| {
            std::fs::metadata(p)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
        }),
    }
}

/// Stage a material's textures (and its `<MaterialRef>`
/// chain, depth/cycle bounded): split-DDS sets combined
/// into one `.dds` through the tex engine's assembly,
/// raster textures verbatim, missing references named.
fn stage_material_textures(
    source: &dyn ModelSource,
    staging: &StagingDir,
    material: &ResolvedMaterial,
    staged: &mut Vec<String>,
    missing: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    let mut queue: Vec<(String, Vec<u8>, usize)> =
        vec![(material.inner.clone(), material.bytes.clone(), 0)];
    let mut visited: HashSet<String> = HashSet::new();
    while let Some((inner, bytes, depth)) = queue.pop() {
        if !visited.insert(inner.to_ascii_lowercase()) {
            continue;
        }
        let Some(parsed) = crate::material::MaterialFile::parse(&bytes) else {
            warnings.push(format!(
                "material {inner} did not parse; its textures were not staged"
            ));
            continue;
        };
        for reference in parsed.texture_files() {
            stage_texture_reference(
                source, staging, &inner, reference, staged, missing, warnings,
            );
        }
        if depth >= 4 {
            continue;
        }
        for reference in material_refs(&parsed) {
            // <MaterialRef Name="objects/…/overlay" />: path
            // with/without .mtl, root- or folder-relative.
            let normalized = reference.replace('\\', "/");
            let normalized = normalized.trim_start_matches('/');
            let mut candidates = vec![normalized.to_owned()];
            if !crate::util::ends_with_ignore_case(normalized, ".mtl") {
                candidates.push(format!("{normalized}.mtl"));
            }
            candidates.push(join_inner(folder_of(&inner), file_name_of(normalized)));
            if !crate::util::ends_with_ignore_case(normalized, ".mtl") {
                candidates.push(join_inner(
                    folder_of(&inner),
                    &format!("{}.mtl", file_name_of(normalized)),
                ));
            }
            let mut resolved = None;
            for candidate in candidates {
                if let Some(found) = source.read(&candidate) {
                    resolved = Some(found);
                    break;
                }
            }
            match resolved {
                Some((found_inner, found_bytes)) => {
                    if !staged.iter().any(|s| s.eq_ignore_ascii_case(&found_inner)) {
                        match staging.write_inner(&found_inner, &found_bytes) {
                            Ok(_) => staged.push(found_inner.clone()),
                            Err(e) => warnings.push(e.to_string()),
                        }
                    }
                    queue.push((found_inner, found_bytes, depth + 1));
                }
                None => warnings.push(format!(
                    "referenced material {reference} (from {inner}) not found in the source"
                )),
            }
        }
    }
}

/// `<MaterialRef Name="…">` values in a parsed material.
fn material_refs(parsed: &crate::material::MaterialFile) -> Vec<String> {
    use crate::material::{MaterialChild, SubEntry};
    let mut out = Vec::new();
    for child in &parsed.root.children {
        if let MaterialChild::SubMaterials(sub) = child {
            for entry in &sub.entries {
                if let SubEntry::Ref(attrs) = entry
                    && let Some((_, name)) =
                        attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case("Name"))
                    && !name.is_empty()
                {
                    out.push(name.clone());
                }
            }
        }
    }
    out
}

/// Stage one texture reference from a material. References
/// are usually root-relative (`textures/…/x.tif`) while the
/// shipped file is the split-DDS set `x.dds` + parts; both
/// spellings, plus material-folder-relative, are tried.
fn stage_texture_reference(
    source: &dyn ModelSource,
    staging: &StagingDir,
    material_inner: &str,
    reference: &str,
    staged: &mut Vec<String>,
    missing: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    let normalized = reference.replace('\\', "/");
    let normalized = normalized.trim_start_matches('/').to_owned();
    if normalized.is_empty() {
        return;
    }
    let mut bases = vec![normalized.clone()];
    bases.push(join_inner(folder_of(material_inner), &normalized));
    // De-duplicate while keeping order.
    let mut seen = HashSet::new();
    bases.retain(|b| seen.insert(b.to_ascii_lowercase()));

    for base in &bases {
        // Split-DDS set at stem.dds (the shipped shape).
        let dds_inner = with_extension(base, "dds");
        if let Some((found, main_bytes)) = source.read(&dds_inner) {
            stage_dds_set(source, staging, &found, &main_bytes, staged, warnings);
            return;
        }
        // Alpha-only set (x.dds.a without a colour main).
        let alpha_inner = format!("{dds_inner}.a");
        if let Some((found, alpha_bytes)) = source.read(&alpha_inner) {
            let base_found = found[..found.len() - 2].to_owned();
            stage_dds_set_alpha_only(source, staging, &base_found, &alpha_bytes, staged, warnings);
            return;
        }
        // Raster texture exactly as referenced (.tif/.png/…).
        if let Some((found, bytes)) = source.read(base) {
            match staging.write_inner(&found, &bytes) {
                Ok(_) => staged.push(found),
                Err(e) => warnings.push(e.to_string()),
            }
            return;
        }
        // Same stem, other raster spellings.
        for ext in ["tif", "tiff", "png", "tga", "jpg"] {
            let candidate = with_extension(base, ext);
            if let Some((found, bytes)) = source.read(&candidate) {
                match staging.write_inner(&found, &bytes) {
                    Ok(_) => staged.push(found),
                    Err(e) => warnings.push(e.to_string()),
                }
                return;
            }
        }
    }
    missing.push(reference.to_owned());
}

/// Replace `inner`'s extension (or append one).
fn with_extension(inner: &str, ext: &str) -> String {
    let folder = folder_of(inner);
    let stem = stem_of(inner);
    join_inner(folder, &format!("{stem}.{ext}"))
}

/// A split set's parts read through the source.
struct SetParts {
    /// Colour mip chunks, largest first.
    colour_chunks: Vec<Vec<u8>>,
    alpha_main: Option<Vec<u8>>,
    /// Alpha mip chunks, largest first.
    alpha_chunks: Vec<Vec<u8>>,
}

/// Read a split set's parts through the source.
fn read_set_parts(source: &dyn ModelSource, base_inner: &str) -> SetParts {
    let collect = |alpha: bool| -> Vec<Vec<u8>> {
        let mut parts: Vec<(u32, Vec<u8>)> = Vec::new();
        for n in 1..=63u32 {
            let candidate = if alpha {
                format!("{base_inner}.{n}a")
            } else {
                format!("{base_inner}.{n}")
            };
            match source.read(&candidate) {
                Some((_, bytes)) => parts.push((n, bytes)),
                None => break,
            }
        }
        parts.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
        parts.into_iter().map(|(_, bytes)| bytes).collect()
    };
    let alpha_main = source
        .read(&format!("{base_inner}.a"))
        .map(|(_, bytes)| bytes);
    SetParts {
        colour_chunks: collect(false),
        alpha_main,
        alpha_chunks: collect(true),
    }
}

/// Combine a split-DDS set into staged files: colour as one
/// `x.dds` (header + largest-first mip chunks + main tail,
/// validated by the tex engine's assembly), alpha companion
/// as combined `x.dds.a` beside it. A set the tex engine
/// rejects is staged as its raw parts with a warning, so
/// the converter still sees what shipped.
fn stage_dds_set(
    source: &dyn ModelSource,
    staging: &StagingDir,
    base_inner: &str,
    main_bytes: &[u8],
    staged: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    let SetParts {
        colour_chunks: chunks,
        alpha_main,
        alpha_chunks,
    } = read_set_parts(source, base_inner);
    match crate::tex::kcd::assemble_parts(main_bytes.to_vec(), false, &chunks) {
        Ok(_) => {
            let combined = combine_dds(main_bytes, &chunks, false);
            match staging.write_inner(base_inner, &combined) {
                Ok(_) => staged.push(base_inner.to_owned()),
                Err(e) => warnings.push(e.to_string()),
            }
        }
        Err(e) => {
            warnings.push(format!(
                "texture {base_inner}: split set did not assemble ({e}); staged raw parts"
            ));
            stage_raw_parts(
                staging, base_inner, main_bytes, &chunks, false, staged, warnings,
            );
        }
    }
    if let Some(alpha_bytes) = alpha_main {
        let alpha_inner = format!("{base_inner}.a");
        match crate::tex::kcd::assemble_parts(alpha_bytes.clone(), true, &alpha_chunks) {
            Ok(_) => {
                let combined = combine_dds(&alpha_bytes, &alpha_chunks, true);
                match staging.write_inner(&alpha_inner, &combined) {
                    Ok(_) => staged.push(alpha_inner),
                    Err(e) => warnings.push(e.to_string()),
                }
            }
            Err(e) => {
                warnings.push(format!(
                    "texture {alpha_inner}: alpha set did not assemble ({e}); staged raw parts"
                ));
                stage_raw_parts(
                    staging,
                    &alpha_inner,
                    &alpha_bytes,
                    &alpha_chunks,
                    true,
                    staged,
                    warnings,
                );
            }
        }
    }
}

fn stage_dds_set_alpha_only(
    source: &dyn ModelSource,
    staging: &StagingDir,
    base_inner: &str,
    alpha_bytes: &[u8],
    staged: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    // No colour main: stage the alpha companion combined
    // under its own name; the converter decides what to do
    // with an alpha-only texture.
    let alpha_inner = format!("{base_inner}.a");
    let alpha_chunks = read_set_parts(source, base_inner).alpha_chunks;
    let combined = combine_dds(alpha_bytes, &alpha_chunks, true);
    match staging.write_inner(&alpha_inner, &combined) {
        Ok(_) => staged.push(alpha_inner),
        Err(e) => warnings.push(e.to_string()),
    }
    warnings.push(format!(
        "texture {base_inner}: only the alpha companion (.dds.a) was found"
    ));
}

/// Header + chunks (largest first) + main tail = one
/// combined DDS. Alpha companions keep their magic-trimmed
/// header spelling, as shipped.
fn combine_dds(main: &[u8], chunks_largest_first: &[Vec<u8>], trimmed_magic: bool) -> Vec<u8> {
    let header_len = dds_header_len(main, trimmed_magic).min(main.len());
    let total = main.len() + chunks_largest_first.iter().map(Vec::len).sum::<usize>();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&main[..header_len]);
    for chunk in chunks_largest_first {
        out.extend_from_slice(chunk);
    }
    out.extend_from_slice(&main[header_len..]);
    out
}

fn dds_header_len(main: &[u8], trimmed_magic: bool) -> usize {
    // Magic (4, absent on alpha) + DDS_HEADER (124), plus
    // the DX10 extension (20) when the FourCC says so.
    let base = if trimmed_magic { 124 } else { 128 };
    let four_cc_at = if trimmed_magic { 80 } else { 84 };
    if main.get(four_cc_at..four_cc_at + 4) == Some(b"DX10".as_slice()) {
        base + 20
    } else {
        base
    }
}

fn stage_raw_parts(
    staging: &StagingDir,
    base_inner: &str,
    main: &[u8],
    chunks_largest_first: &[Vec<u8>],
    alpha: bool,
    staged: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    match staging.write_inner(base_inner, main) {
        Ok(_) => staged.push(base_inner.to_owned()),
        Err(e) => warnings.push(e.to_string()),
    }
    // Chunks arrive largest-first (.N .. .1); names count
    // back up from the total.
    let total = chunks_largest_first.len();
    for (i, chunk) in chunks_largest_first.iter().enumerate() {
        let n = total - i;
        let inner = if alpha {
            // base_inner is already x.dds.a; parts are x.dds.Na.
            format!("{}.{n}a", &base_inner[..base_inner.len() - 2])
        } else {
            format!("{base_inner}.{n}")
        };
        match staging.write_inner(&inner, chunk) {
            Ok(_) => staged.push(inner),
            Err(e) => warnings.push(e.to_string()),
        }
    }
}

/// One-shot Blender startup script importing `glb`: no
/// add-on install, no IPC, nothing written into Blender's
/// config. The GLB path rides in as a Python string literal
/// with backslashes/quotes escaped (Windows paths).
#[must_use]
pub fn blender_import_script(glb: &Path) -> String {
    let path = glb
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('\'', "\\'");
    format!(
        "import bpy\n\
         # ModForge one-shot GLB import (no add-on, no IPC).\n\
         bpy.ops.object.select_all(action='SELECT')\n\
         bpy.ops.object.delete()\n\
         bpy.ops.import_scene.gltf(filepath='{path}')\n"
    )
}

/// Launch Blender with a one-shot script importing `glb`.
/// The script file lives beside the GLB (`.modforge-import.py`
/// in the same folder — visible and removable, never in
/// Blender's config) because Blender must read it after
/// ModForge may have exited; it is overwritten each launch.
/// Returns the script path. Blender itself is spawned
/// detached (its GUI lifetime is the user's).
pub fn open_in_blender(blender: &Path, glb: &Path) -> Result<PathBuf> {
    if glb.is_dir() {
        // A character export folder: its generated script
        // is the entry point, never regenerated silently.
        let script_path = glb.join("modforge-import.py");
        if !script_path.is_file() {
            return Err(Error::msg(format!(
                "character export folder {} has no modforge-import.py; re-export the .cdf",
                glb.display()
            )));
        }
        return open_in_blender_script(blender, &script_path);
    }
    if !glb.is_file() {
        return Err(Error::msg(format!(
            "GLB to open does not exist: {}",
            glb.display()
        )));
    }
    // A rigged export's generated script beside the GLB
    // (proxy segregation / armature merge) wins over the
    // plain one-shot import.
    let rigged_script = glb.with_extension("modforge-import.py");
    if rigged_script.is_file()
        && std::fs::read_to_string(&rigged_script)
            .is_ok_and(|text| text.contains(rigged::SCRIPT_MARKER))
    {
        return open_in_blender_script(blender, &rigged_script);
    }
    let script_path = rigged_script;
    crate::util::write_atomic(&script_path, blender_import_script(glb).as_bytes())?;
    open_in_blender_script(blender, &script_path)
}

/// Launch Blender with an existing generated import script
/// (rigged/character exports). The script is explicit and
/// user-inspectable; nothing is installed into Blender's
/// config and no add-on/IPC is involved.
pub fn open_in_blender_script(blender: &Path, script_path: &Path) -> Result<PathBuf> {
    if !script_path.is_file() {
        return Err(Error::msg(format!(
            "Blender import script does not exist: {}",
            script_path.display()
        )));
    }
    let mut command = std::process::Command::new(blender);
    command
        .arg("--python")
        .arg(script_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000);
    }
    command.spawn().map_err(|e| {
        Error::msg(format!(
            "could not launch Blender ({}): {e}",
            blender.display()
        ))
    })?;
    Ok(script_path.to_path_buf())
}

mod rigged;
pub use rigged::{
    blender_rigged_script, inject_skin_uvs, parse_cdf, resolve_skeleton, skin_uvs, CdfAttachment,
    CdfInfo, SkeletonResolution,
};

#[cfg(test)]
mod tests;
