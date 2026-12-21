//! PTF checker + whole-mod validation (`--validate <mod-folder>`).
//!
//! Scans one mod folder — loose files under `Data/` plus the
//! entries of `Data/*.pak` (central directory only, except table
//! XML, which is decompressed for the well-formedness and
//! dummy-row checks) — and classifies the patch-table shapes
//! that are known to break or silently not apply:
//!
//! - a 0-byte vanilla-named `Libs/Tables/**/*.tbl` crashes game
//!   startup on 1.5.6 (verified 2026-12-17, no XML fallback);
//! - the same 0-byte `.tbl` beside a `__<mod>` patch table is
//!   the harmless shadow export itself generates;
//! - a non-empty `.tbl` is a real binary table export will not
//!   pack from loose files, so it is easy to ship by accident
//!   without it ever reaching the game;
//! - a vanilla-named table XML (no `__<mod>` patch suffix)
//!   overrides the whole vanilla table instead of patching it;
//! - dummy rows with an empty `id` (the anyperk shape) are
//!   flagged; whether they alone break loading is untested.
//!
//! Plus the manifest parse check and localisation-key checks:
//! keys referenced from table XML (`UIName`/`UIDesc`/`UIInfo`
//! and the other [`crate::model::LANG_ATTR_HINTS`], plus
//! `StringName`) that the mod's own localisation
//! (`Localization/<Language>_xml.pak` entries and loose
//! `Localization/<Language>_xml/*.xml`) does not define are a
//! warning, never an error — the base game or another mod may
//! provide them, and only then does the raw key show in game.
//! Defined keys no table XML references are info: they may
//! deliberately override base-game text or be used from Lua /
//! dialog, which this scan does not read. Both are aggregated
//! per file (count + sampled key names) so a vanilla-override
//! mod does not flood the report key by key.
//!
//! It also recognises mods authored against the KCD2Tools
//! Sound / Animation frameworks (INI packs, patch `.adb` /
//! clipswaps / controllerdefs) and reports the dependency
//! with its evidence paths — detect-and-link-out, never a
//! port of either runtime, and not a finding: whether the
//! framework is installed is the user's install, not this
//! mod's defect.
//!
//! Main `.dds` textures are header-checked too (magic, header
//! sizes, non-zero dimensions, a mip count the dimensions can
//! hold, DX10 extension present): only the first 148 bytes are
//! read, loose or pak, never the whole texture. Split parts
//! (`.dds.1`, `.dds.a`, …) are payload and are not checked —
//! the alpha companion's header deliberately has no magic.
//!
//! Nothing is rewritten: the checker only reports (an
//! in-place fix offer is roadmap).
//! The table classification itself ([`classify_table_entry`],
//! [`is_patch_table_name`]) is shared with export, mod merge
//! and the conflict checker so the three cannot drift apart.

use crate::error::{Error, Result};
use crate::paths::{existing_child_ci, is_stage_inner, is_stage_rel};
use crate::util::ends_with_ignore_case;
use crate::xml::XmlNode;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// PTF patch-table file name: `<table>__<mod>.xml` (or `.tbl`).
/// Anything else under `Libs/Tables` carries a vanilla table
/// name and shadows the base game's table of that name.
#[must_use]
pub fn is_patch_table_name(rel: &str) -> bool {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    // Both sides named: `__mod.xml` has no table and
    // `table__.xml` no mod — neither is a patch, and calling
    // them one hid a vanilla override from the checker,
    // excluded it from conflicts, and made export generate
    // a .tbl shadow beside it.
    stem.rsplit_once("__")
        .is_some_and(|(table, suffix)| !table.is_empty() && !suffix.is_empty())
}

/// True for a path inside the table tree (pak-entry namespace,
/// `/` separators, case-insensitive like the game FS).
fn in_tables(inner: &str) -> bool {
    inner
        .get(.."libs/tables/".len())
        .is_some_and(|p| p.eq_ignore_ascii_case("libs/tables/"))
}

/// A table XML entry: the only entries whose bytes validation
/// decompresses (well-formedness + dummy-row checks).
#[must_use]
pub fn is_table_xml(inner: &str) -> bool {
    in_tables(inner) && ends_with_ignore_case(inner, ".xml")
}

/// Classify one `Libs/Tables/**` entry by name + size alone
/// (central-directory data; nothing decompressed). `None` =
/// nothing to flag (patch-table XML, other extensions, or a
/// path outside the table tree).
#[must_use]
pub fn classify_table_entry(inner: &str, size: u64) -> Option<FindingKind> {
    if !in_tables(inner) {
        return None;
    }
    if ends_with_ignore_case(inner, ".tbl") {
        return Some(match (size, is_patch_table_name(inner)) {
            (0, false) => FindingKind::EmptyVanillaTbl,
            (0, true) => FindingKind::EmptyPatchTbl,
            _ => FindingKind::BinaryTbl,
        });
    }
    if ends_with_ignore_case(inner, ".xml") && !is_patch_table_name(inner) {
        return Some(FindingKind::VanillaTableOverride);
    }
    None
}

/// Classify one shipped entry as a broken texture by name +
/// size alone (central-directory data; nothing decompressed).
/// Only the main `.dds` is checked: split parts (`.dds.1`,
/// `.dds.a`, …) are mip/alpha payload and may legitimately be
/// tiny, and a partial mip override ships parts without a
/// main on purpose — neither is flagged.
#[must_use]
pub fn classify_texture_entry(inner: &str, size: u64) -> Option<FindingKind> {
    (is_main_dds(inner) && size < DDS_HEADER_BYTES).then_some(FindingKind::TruncatedDds)
}

/// Magic (4) + DDS_HEADER (124); a DX10 header adds 20 more.
const DDS_HEADER_BYTES: u64 = 128;
const DDS_DX10_HEADER_BYTES: u64 = 148;

/// The main `.dds` of a texture (split parts end `.dds.1`,
/// `.dds.a`, … and are payload, not headers).
#[must_use]
pub fn is_main_dds(inner: &str) -> bool {
    ends_with_ignore_case(inner, ".dds")
}

/// Problems in a main `.dds` header, joined for the finding
/// detail; `None` = nothing to flag. `bytes` is the first
/// [`DDS_DX10_HEADER_BYTES`] bytes (or the whole file when
/// shorter — under a header is [`FindingKind::TruncatedDds`]'s
/// call, reported by name+size, so this stays silent there),
/// `total_size` the entry's full size. Only shapes that cannot
/// be a texture are flagged — magic, the two fixed header
/// sizes, zero dimensions, a mip count larger than the
/// dimensions can hold (or zero while the mip flag claims
/// one), a FourCC pixel format with no FourCC, a DX10 FourCC
/// whose extension header is cut off or names no format.
/// Non-power-of-two dimensions and unusual formats are the
/// mod's business (UI textures are legitimately NPOT) and
/// pass.
#[must_use]
pub fn dds_header_problems(bytes: &[u8], total_size: u64) -> Option<String> {
    if bytes.len() < DDS_HEADER_BYTES as usize {
        return None;
    }
    let u32_at = |off: usize| {
        u32::from_le_bytes(
            bytes[off..off + 4]
                .try_into()
                .expect("header slice checked"),
        )
    };
    let mut problems: Vec<String> = Vec::new();
    if &bytes[..4] != b"DDS " {
        problems.push("bad magic (not \"DDS \")".to_owned());
    }
    if u32_at(4) != 124 {
        problems.push(format!("header size {} (want 124)", u32_at(4)));
    }
    let (height, width) = (u32_at(12), u32_at(16));
    if width == 0 || height == 0 {
        problems.push(format!("zero dimension ({width}x{height})"));
    } else if u32_at(8) & 0x2_0000 != 0 {
        // DDSD_MIPMAPCOUNT: only then is dwMipMapCount
        // meaningful — without the flag the field is unused
        // and writers leave anything in it, so flagging a
        // large value there warned on legal textures.
        // Levels in a full chain down to 1x1; more mips than
        // that is a lying header no loader can honour.
        let max_mips = 32 - width.max(height).leading_zeros();
        let mips = u32_at(28);
        if mips > max_mips {
            problems.push(format!(
                "mip count {mips} exceeds the {max_mips} levels {width}x{height} can hold"
            ));
        } else if mips == 0 {
            problems.push("mip flag set but mip count is 0".to_owned());
        }
    }
    if u32_at(76) != 32 {
        problems.push(format!("pixel-format size {} (want 32)", u32_at(76)));
    }
    let four_cc = &bytes[84..88];
    // DDPF_FOURCC gates the field: without it those bytes are
    // the RGB bit count/masks union, not a FourCC at all.
    let has_four_cc = u32_at(80) & 0x4 != 0;
    if has_four_cc && four_cc == [0, 0, 0, 0] {
        problems.push("FourCC pixel format with no FourCC".to_owned());
    }
    if has_four_cc && four_cc == b"DX10" {
        if total_size < DDS_DX10_HEADER_BYTES {
            problems.push(format!(
                "DX10 header cut off ({total_size} bytes, want at least {DDS_DX10_HEADER_BYTES})"
            ));
        } else if bytes.len() >= 132 && u32_at(128) == 0 {
            problems.push("DX10 header names no DXGI format".to_owned());
        }
    }
    (!problems.is_empty()).then(|| problems.join("; "))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FindingKind {
    /// 0-byte vanilla-named `.tbl`: startup crash risk.
    EmptyVanillaTbl,
    /// 0-byte `__<mod>` patch `.tbl`: the generated shadow.
    EmptyPatchTbl,
    /// Non-empty `.tbl`: export does not pack it loose.
    BinaryTbl,
    /// Vanilla-named table XML: whole-table override.
    VanillaTableOverride,
    /// Table XML row(s) with an empty `id` attribute.
    DummyEmptyIdRow,
    /// Table XML that does not parse as one XML document.
    MalformedTableXml,
    /// No `mod.manifest` in the mod folder.
    MissingManifest,
    /// `mod.manifest` unreadable, unparseable, or blank modid.
    MalformedManifest,
    /// Manifest modid outside ModForge's id rule (kept verbatim;
    /// imported mods in the wild do this).
    InvalidModId,
    /// Manifest modid carries digits: allowed (shipped mods
    /// do, the game loads them), outside the preferred
    /// letters-and-underscore rule. Warning, never error.
    DigitModId,
    /// Manifest supports claims every future game version
    /// (`*`, `1.*`): allowed by the game, might cause
    /// issues on untested versions. Warning, never error.
    BroadSupportsVersion,
    /// A `Data/*.pak` whose central directory cannot be read.
    UnreadablePak,
    /// Localisation key(s) referenced by this table XML but
    /// defined in none of the mod's localisation. Warning, not
    /// error: the base game or another mod may provide them.
    MissingLangKey,
    /// Localisation key(s) defined here but referenced by no
    /// table XML in the mod. Info: overriding base-game text
    /// and Lua/dialog use look exactly like dead strings here.
    UnusedLangKey,
    /// Main `.dds` shorter than a DDS header (128 bytes:
    /// magic + header): cannot be a texture, split-set main
    /// included (its parts carry payload, the main carries
    /// the header). Split parts (`.dds.1`, `.dds.a`, …) are
    /// payload and are not size-checked.
    TruncatedDds,
    /// Main `.dds` whose header cannot describe a texture
    /// (see [`dds_header_problems`]). Warning: the game may
    /// still refuse it, and only the first 148 bytes were read.
    InvalidDdsHeader,
}

impl FindingKind {
    #[must_use]
    pub const fn severity(self) -> Severity {
        match self {
            Self::EmptyVanillaTbl
            | Self::MalformedTableXml
            | Self::MissingManifest
            | Self::MalformedManifest
            | Self::UnreadablePak => Severity::Error,
            Self::BinaryTbl
            | Self::VanillaTableOverride
            | Self::DummyEmptyIdRow
            | Self::InvalidModId
            | Self::DigitModId
            | Self::BroadSupportsVersion
            | Self::MissingLangKey
            | Self::TruncatedDds
            | Self::InvalidDdsHeader => Severity::Warning,
            Self::EmptyPatchTbl | Self::UnusedLangKey => Severity::Info,
        }
    }

    /// Stable machine-readable name (`--json` consumers).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EmptyVanillaTbl => "empty-vanilla-tbl",
            Self::EmptyPatchTbl => "empty-patch-tbl",
            Self::BinaryTbl => "binary-tbl",
            Self::VanillaTableOverride => "vanilla-table-override",
            Self::DummyEmptyIdRow => "dummy-empty-id-row",
            Self::MalformedTableXml => "malformed-table-xml",
            Self::MissingManifest => "missing-manifest",
            Self::MalformedManifest => "malformed-manifest",
            Self::InvalidModId => "invalid-mod-id",
            Self::DigitModId => "digit-mod-id",
            Self::BroadSupportsVersion => "broad-supports-version",
            Self::UnreadablePak => "unreadable-pak",
            Self::MissingLangKey => "missing-lang-key",
            Self::UnusedLangKey => "unused-lang-key",
            Self::TruncatedDds => "truncated-dds",
            Self::InvalidDdsHeader => "invalid-dds-header",
        }
    }

    const fn message(self) -> &'static str {
        match self {
            Self::EmptyVanillaTbl => {
                "0-byte vanilla-named .tbl crashes game startup (1.5.6, no XML fallback); drop it"
            }
            Self::EmptyPatchTbl => "0-byte patch-table .tbl shadow (harmless; export generates it)",
            Self::BinaryTbl => {
                "non-empty .tbl: export does not pack loose binary tables, so it may never reach the game"
            }
            Self::VanillaTableOverride => {
                "vanilla-named table XML overrides the whole vanilla table (not a __<mod> patch)"
            }
            Self::DummyEmptyIdRow => {
                "dummy row(s) with empty id; whether they alone break loading is untested, clean them up"
            }
            Self::MalformedTableXml => "table XML does not parse as one XML document",
            Self::MissingManifest => "no mod.manifest; the game will not load this mod",
            Self::MalformedManifest => "mod.manifest does not parse or has a blank modid",
            Self::InvalidModId => {
                "manifest modid is outside the modid rule (kept verbatim)"
            }
            Self::DigitModId => {
                "manifest modid contains digits; lowercase letters and underscore are preferred (kept verbatim)"
            }
            Self::BroadSupportsVersion => {
                "manifest supports claims every future game version and might cause issues on untested ones (kept verbatim; pin e.g. 1.5.* if it was only tested there)"
            }
            Self::UnreadablePak => "pak cannot be read; its entries were not checked",
            Self::MissingLangKey => {
                "localisation key(s) referenced here are not defined in the mod's localisation \
                 (the base game or another mod may provide them; otherwise the raw key shows in game)"
            }
            Self::UnusedLangKey => {
                "localisation key(s) defined here are not referenced by the mod's table XML \
                 (may override base-game text or be used from Lua/dialog; otherwise dead strings)"
            }
            Self::TruncatedDds => {
                "main .dds is shorter than a DDS header (128 bytes); it cannot load as a texture \
                 (split parts .dds.1/.dds.a are payload and are not checked)"
            }
            Self::InvalidDdsHeader => {
                "main .dds header is invalid; it may not load as a texture \
                 (split parts .dds.1/.dds.a are payload and are not checked)"
            }
        }
    }
}

/// A KCD2Tools framework a mod can be authored against.
/// Detection is by shipped file shape only (the formats are
/// documented upstream and still moving; ROADMAP tracks
/// them) — ModForge links out, it does not implement either
/// runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Framework {
    Sound,
    Animation,
}

impl Framework {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sound => "sound-framework",
            Self::Animation => "animation-framework",
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sound => "Sound Framework",
            Self::Animation => "Animation Framework",
        }
    }

    #[must_use]
    pub const fn github_url(self) -> &'static str {
        match self {
            Self::Sound => "https://github.com/tkhquang/KCD2Tools/tree/main/SoundFramework",
            Self::Animation => "https://github.com/tkhquang/KCD2Tools/tree/main/AnimationFramework",
        }
    }

    #[must_use]
    pub const fn nexus_url(self) -> &'static str {
        match self {
            Self::Sound => "https://www.nexusmods.com/kingdomcomedeliverance2/mods/3860",
            Self::Animation => "https://www.nexusmods.com/kingdomcomedeliverance2/mods/3981",
        }
    }
}

/// One detected framework dependency: the framework plus the
/// exact shipped paths that prove it (loose mod-relative, or
/// `Data/<pak>:<inner>`), sorted and deduped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameworkDependency {
    pub framework: Framework,
    pub evidence: Vec<String>,
}

impl FrameworkDependency {
    /// One-line toast summary (callers add their subject:
    /// "Depends on …", "Merged mod depends on …"). The one
    /// home for this wording; the full report line with both
    /// links is in [`ValidationReport::to_text`].
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "{} (KCD2Tools): {} — install it separately: {}",
            self.framework.name(),
            self.evidence.join(", "),
            self.framework.nexus_url(),
        )
    }
}

/// Classify one shipped path (loose mod-relative or pak
/// inner, `/` separators) as framework-authored content:
///
/// - Sound: an `.ini` pack under a `SoundFramework/` folder
///   (mod root, `Data/`, or a pak inner path);
/// - Animation: `<database>__<modid>.adb` Mannequin patch,
///   `clipswaps__<modid>.xml`, or
///   `<stem>_controllerdefs__<modid>.xml`.
///
/// Case-insensitive like the game FS. A whole-database `.adb`
/// (no `__<modid>` suffix) is ordinary mod content, not a
/// framework patch, and does not match.
#[must_use]
pub fn detect_framework_path(rel: &str) -> Option<Framework> {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    if ends_with_ignore_case(file, ".ini")
        && rel
            .split('/')
            .any(|part| part.eq_ignore_ascii_case("SoundFramework"))
    {
        return Some(Framework::Sound);
    }
    // Extension first: this runs over every shipped path in
    // the mod (loose + pak central directory), and only
    // `.adb`/`.xml` can be Animation patches — the stem scans
    // below must not run for textures/scripts/audio.
    let is_adb = ends_with_ignore_case(file, ".adb");
    if !is_adb && !ends_with_ignore_case(file, ".xml") {
        return None;
    }
    // No lowercase copy (see above).
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let patch_suffix = stem
        .rsplit_once("__")
        .is_some_and(|(base, suffix)| !base.is_empty() && !suffix.is_empty());
    if patch_suffix
        && (is_adb
            || stem
                .get(.."clipswaps__".len())
                .is_some_and(|p| p.eq_ignore_ascii_case("clipswaps__"))
            || crate::util::contains_ignore_case(stem, "_controllerdefs__"))
    {
        return Some(Framework::Animation);
    }
    None
}

/// Where a finding lives: a loose file (path is mod-relative)
/// or an entry inside a pak (path is the inner path, origin
/// carries the mod-relative pak path).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Origin {
    Loose,
    Pak(String),
}

impl Origin {
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Loose => "loose",
            Self::Pak(pak) => pak,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub kind: FindingKind,
    pub path: String,
    pub origin: Origin,
    /// Detail beyond the kind's standard message (counts,
    /// parse errors); empty when the standard message suffices.
    pub detail: String,
}

impl Finding {
    #[must_use]
    pub const fn severity(&self) -> Severity {
        self.kind.severity()
    }

    /// `Data/Libs/Tables/x.tbl` loose, `Data/x.pak:Libs/Tables/x.tbl` packed.
    #[must_use]
    pub fn location(&self) -> String {
        match &self.origin {
            Origin::Loose => self.path.clone(),
            Origin::Pak(pak) => format!("{pak}:{}", self.path),
        }
    }

    #[must_use]
    pub fn message(&self) -> String {
        if self.detail.is_empty() {
            self.kind.message().to_owned()
        } else {
            format!("{} ({})", self.kind.message(), self.detail)
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ValidationReport {
    pub mod_dir: PathBuf,
    /// Manifest modid when one parsed (verbatim, even if it
    /// breaks the id rule); `None` when missing/unparseable.
    pub mod_id: Option<String>,
    pub loose_files: usize,
    pub paks: usize,
    pub pak_entries: usize,
    pub table_xml_checked: usize,
    /// Distinct localisation keys referenced by table XML.
    pub lang_keys_referenced: usize,
    /// Distinct localisation keys defined by the mod (union
    /// over every language/source it ships).
    pub lang_keys_defined: usize,
    /// Sorted by severity, then location; duplicates removed.
    pub findings: Vec<Finding>,
    /// KCD2Tools framework dependencies detected from shipped
    /// file shapes, in framework order. Not findings: the
    /// framework being absent is an install state, and this
    /// scan cannot see other mods.
    pub frameworks: Vec<FrameworkDependency>,
}

impl ValidationReport {
    #[must_use]
    pub fn count(&self, severity: Severity) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity() == severity)
            .count()
    }

    /// `(errors, warnings, infos)` in one pass — the text,
    /// JSON and GUI summaries all want the triple, and three
    /// `count` scans over a large report are pure waste.
    #[must_use]
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut counts = (0, 0, 0);
        for f in &self.findings {
            match f.severity() {
                Severity::Error => counts.0 += 1,
                Severity::Warning => counts.1 += 1,
                Severity::Info => counts.2 += 1,
            }
        }
        counts
    }

    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.count(Severity::Error) > 0
    }

    #[must_use]
    pub fn to_text(&self) -> String {
        let mut out = format!(
            "Validate {} (modid: {})\nScanned {} loose file(s), {} pak(s) ({} entries), {} table XML file(s); {} localisation key(s) referenced, {} defined.\n",
            self.mod_dir.display(),
            self.mod_id.as_deref().unwrap_or("unknown"),
            self.loose_files,
            self.paks,
            self.pak_entries,
            self.table_xml_checked,
            self.lang_keys_referenced,
            self.lang_keys_defined,
        );
        use std::fmt::Write as _;
        for f in &self.findings {
            let _ = writeln!(
                out,
                "{} [{}] {} — {}",
                f.severity().as_str(),
                f.kind.as_str(),
                f.location(),
                f.message()
            );
        }
        for dep in &self.frameworks {
            let _ = writeln!(
                out,
                "dependency [{}] {} — authored against it ({}); install it separately: {} · {}",
                dep.framework.as_str(),
                dep.framework.name(),
                dep.evidence.join(", "),
                dep.framework.github_url(),
                dep.framework.nexus_url(),
            );
        }
        let (errors, warnings, infos) = self.counts();
        let _ = writeln!(
            out,
            "Result: {errors} error(s), {warnings} warning(s), {infos} info — {}",
            if errors > 0 { "FAIL" } else { "OK" }
        );
        out
    }

    /// Machine-readable form for `--validate --json`; same
    /// verdicts as [`ValidationReport::to_text`].
    #[must_use]
    pub fn to_json(&self) -> String {
        let findings: Vec<serde_json::Value> = self
            .findings
            .iter()
            .map(|f| {
                serde_json::json!({
                    "severity": f.severity().as_str(),
                    "kind": f.kind.as_str(),
                    "path": f.path,
                    "origin": f.origin.as_str(),
                    "message": f.message(),
                })
            })
            .collect();
        let (errors, warnings, infos) = self.counts();
        serde_json::json!({
            "modDir": self.mod_dir.to_string_lossy(),
            "modId": self.mod_id,
            "looseFiles": self.loose_files,
            "paks": self.paks,
            "pakEntries": self.pak_entries,
            "tableXmlChecked": self.table_xml_checked,
            "langKeysReferenced": self.lang_keys_referenced,
            "langKeysDefined": self.lang_keys_defined,
            "errors": errors,
            "warnings": warnings,
            "infos": infos,
            "findings": findings,
            "frameworks": self.frameworks.iter().map(|dep| serde_json::json!({
                "kind": dep.framework.as_str(),
                "name": dep.framework.name(),
                "evidence": dep.evidence,
                "github": dep.framework.github_url(),
                "nexus": dep.framework.nexus_url(),
            })).collect::<Vec<_>>(),
        })
        .to_string()
    }
}

/// Parse `--validate` arguments: exactly one mod folder plus an
/// optional `--json` in either position. `None` = usage error.
#[must_use]
pub fn parse_validate_args(args: &[String]) -> Option<(PathBuf, bool)> {
    let mut folder: Option<PathBuf> = None;
    let mut json = false;
    let mut positional_only = false;
    for arg in args {
        if arg == "--" && !positional_only {
            positional_only = true;
        } else if arg == "--json" && !json && !positional_only {
            json = true;
        } else if (!positional_only && arg.starts_with('-')) || folder.is_some() {
            return None;
        } else {
            folder = Some(PathBuf::from(arg));
        }
    }
    folder.map(|f| (f, json))
}

struct Collector {
    findings: Vec<Finding>,
    seen: BTreeSet<(FindingKind, String, String)>,
}

impl Collector {
    fn push(&mut self, kind: FindingKind, path: String, origin: Origin, detail: String) {
        // A pak may carry the same entry twice (or in two
        // casings); one finding per class + location.
        let key = (
            kind,
            origin.as_str().to_ascii_lowercase(),
            path.to_ascii_lowercase(),
        );
        if self.seen.insert(key) {
            self.findings.push(Finding {
                kind,
                path,
                origin,
                detail,
            });
        }
    }
}

/// Localisation keys by location: referenced (per table XML)
/// and defined (per localisation source). Keyed by
/// lowercased origin + path so a pak carrying the same entry
/// twice (or in two casings) merges into one location, like
/// finding dedupe; the first-seen casing is reported.
#[derive(Default)]
struct LangKeys {
    referenced: BTreeMap<(String, String), (String, Origin, BTreeSet<String>)>,
    defined: BTreeMap<(String, String), (String, Origin, BTreeSet<String>)>,
}

impl LangKeys {
    fn add(
        map: &mut BTreeMap<(String, String), (String, Origin, BTreeSet<String>)>,
        path: &str,
        origin: &Origin,
        keys: impl IntoIterator<Item = String>,
    ) {
        let entry = map
            .entry((
                origin.as_str().to_ascii_lowercase(),
                path.to_ascii_lowercase(),
            ))
            .or_insert_with(|| (path.to_owned(), origin.clone(), BTreeSet::new()));
        entry.2.extend(keys);
    }

    /// Emit the aggregated missing/unused findings and fill
    /// the report's distinct-key counts. Missing is judged
    /// against the union of every language the mod ships (a
    /// key defined only in English still resolves, via the
    /// game's fallback, for other languages); unused is
    /// reported per source so the dead strings can be found.
    fn finish(self, collector: &mut Collector, report: &mut ValidationReport) {
        let defined_union: BTreeSet<&str> = self
            .defined
            .values()
            .flat_map(|(_, _, keys)| keys.iter().map(String::as_str))
            .collect();
        let referenced_union: BTreeSet<&str> = self
            .referenced
            .values()
            .flat_map(|(_, _, keys)| keys.iter().map(String::as_str))
            .collect();
        report.lang_keys_defined = defined_union.len();
        report.lang_keys_referenced = referenced_union.len();
        for (path, origin, keys) in self.referenced.values() {
            let missing: Vec<&str> = keys
                .iter()
                .map(String::as_str)
                .filter(|k| !defined_union.contains(k))
                .collect();
            if !missing.is_empty() {
                collector.push(
                    FindingKind::MissingLangKey,
                    path.clone(),
                    origin.clone(),
                    summarise_keys(&missing),
                );
            }
        }
        for (path, origin, keys) in self.defined.values() {
            let unused: Vec<&str> = keys
                .iter()
                .map(String::as_str)
                .filter(|k| !referenced_union.contains(k))
                .collect();
            if !unused.is_empty() {
                collector.push(
                    FindingKind::UnusedLangKey,
                    path.clone(),
                    origin.clone(),
                    summarise_keys(&unused),
                );
            }
        }
    }
}

/// `3 key(s): in_a, nm_b, ui_c (+2 more)` — enough to act on
/// without a finding per key. Sorted here so the detail is
/// deterministic whatever order callers collected keys in.
fn summarise_keys(keys: &[&str]) -> String {
    const SAMPLE: usize = 8;
    let mut keys: Vec<&str> = keys.to_vec();
    keys.sort_unstable();
    let keys = &keys[..];
    let sample = keys[..keys.len().min(SAMPLE)].join(", ");
    if keys.len() > SAMPLE {
        format!(
            "{} key(s): {sample} (+{} more)",
            keys.len(),
            keys.len() - SAMPLE
        )
    } else {
        format!("{} key(s): {sample}", keys.len())
    }
}

/// Localisation keys one parsed table XML references:
/// `LANG_ATTR_HINTS` attributes (`UIName`, `perk_ui_name`, …)
/// plus `StringName` (menu/tutorial tables), matched
/// case-insensitively like the rest of validation. Values
/// containing whitespace are literal text, not keys, and are
/// skipped rather than warned about.
fn collect_lang_refs(node: &XmlNode, out: &mut BTreeSet<String>) {
    for (name, value) in &node.attrs {
        let is_lang_attr = name.eq_ignore_ascii_case("StringName")
            || crate::model::LANG_ATTR_HINTS
                .iter()
                .any(|hint| name.eq_ignore_ascii_case(hint));
        let key = value.trim();
        if is_lang_attr && !key.is_empty() && !key.contains(char::is_whitespace) {
            out.insert(key.to_owned());
        }
    }
    for child in &node.children {
        collect_lang_refs(child, out);
    }
}

/// Rows below the root carrying an empty `id` attribute (the
/// anyperk dummy-row shape). Cheap tree walk over an already
/// parsed document.
fn dummy_empty_id_rows(root: &XmlNode) -> usize {
    fn walk(node: &XmlNode) -> usize {
        let own = usize::from(
            node.attrs
                .iter()
                .any(|(n, v)| n.eq_ignore_ascii_case("id") && v.trim().is_empty()),
        );
        own + node.children.iter().map(walk).sum::<usize>()
    }
    root.children.iter().map(walk).sum()
}

fn check_table_xml(
    collector: &mut Collector,
    report: &mut ValidationReport,
    lang: &mut LangKeys,
    path: String,
    origin: Origin,
    bytes: &[u8],
) {
    report.table_xml_checked += 1;
    match crate::xml::parse(bytes) {
        None => collector.push(FindingKind::MalformedTableXml, path, origin, String::new()),
        Some(root) => {
            let dummies = dummy_empty_id_rows(&root);
            if dummies > 0 {
                collector.push(
                    FindingKind::DummyEmptyIdRow,
                    path.clone(),
                    origin.clone(),
                    format!("{dummies} row(s)"),
                );
            }
            let mut refs = BTreeSet::new();
            collect_lang_refs(&root, &mut refs);
            if !refs.is_empty() {
                LangKeys::add(&mut lang.referenced, &path, &origin, refs);
            }
        }
    }
}

/// One file outside `Data/`: collect defined localisation
/// keys from the sources the game (or export) actually uses —
/// `Localization/<Language>_xml.pak` entries and loose
/// `Localization/<Language>_xml/*.xml` (plus a loose XML
/// directly under `Localization/`). Voice paks
/// (`<Language>.pak`), dialog audio and everything else is
/// not text localisation and is ignored. An unreadable text
/// pak is the same error class as an unreadable data pak:
/// its keys cannot be checked, so referenced keys would
/// otherwise warn as missing against a pak nobody read.
fn check_localization_file(collector: &mut Collector, lang: &mut LangKeys, file: &Path, rel: &str) {
    let mut parts = rel.split('/');
    let (Some(top), Some(second)) = (parts.next(), parts.next()) else {
        return;
    };
    if !top.eq_ignore_ascii_case("localization") {
        return;
    }
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() && ends_with_ignore_case(second, "_xml.pak") {
        match crate::pak::read_entries_filtered_partial(
            file,
            |name| ends_with_ignore_case(name, ".xml"),
            |_| None,
        ) {
            Ok((entries, failures)) => {
                for (name, detail) in failures {
                    collector.push(
                        FindingKind::UnreadablePak,
                        name,
                        Origin::Pak(rel.to_owned()),
                        detail,
                    );
                }
                for entry in entries {
                    let keys: Vec<String> = crate::localization::parse_table(&entry.data)
                        .into_keys()
                        .collect();
                    if !keys.is_empty() {
                        LangKeys::add(
                            &mut lang.defined,
                            &entry.name,
                            &Origin::Pak(rel.to_owned()),
                            keys,
                        );
                    }
                }
            }
            Err(e) => collector.push(
                FindingKind::UnreadablePak,
                rel.to_owned(),
                Origin::Loose,
                e.to_string(),
            ),
        }
        return;
    }
    // Loose table: directly under Localization/, or anywhere
    // under a `<Language>_xml/` source folder. (Dialog/ voice
    // folders and `<Language>/` trees are not text tables.)
    let loose_table = ends_with_ignore_case(rel, ".xml")
        && (rest.is_empty() || ends_with_ignore_case(second, "_xml"));
    if loose_table && let Ok(bytes) = std::fs::read(file) {
        let keys: Vec<String> = crate::localization::parse_table(&bytes)
            .into_keys()
            .collect();
        if !keys.is_empty() {
            LangKeys::add(&mut lang.defined, rel, &Origin::Loose, keys);
        }
    }
}

/// Validate one mod folder. `Err` only when the folder itself
/// cannot be scanned (missing / not a directory); everything
/// wrong *inside* it is a finding, never an early exit.
pub fn validate_mod_folder(mod_dir: &Path) -> Result<ValidationReport> {
    if !mod_dir.is_dir() {
        return Err(Error::msg(format!(
            "not a mod folder (missing or not a directory): {}",
            mod_dir.display()
        )));
    }
    let mut report = ValidationReport {
        mod_dir: mod_dir.to_path_buf(),
        ..Default::default()
    };
    let mut collector = Collector {
        findings: Vec::new(),
        seen: BTreeSet::new(),
    };

    // Manifest: presence + parse + modid shape.
    let manifest = existing_child_ci(mod_dir, "mod.manifest");
    if manifest.is_file() {
        match std::fs::read(&manifest)
            .ok()
            .and_then(|b| crate::services::parse_manifest(&b))
        {
            Some(m) if !m.id.trim().is_empty() => {
                match crate::mods::classify_mod_id(&m.id) {
                    crate::mods::ModIdShape::Preferred => {}
                    crate::mods::ModIdShape::Digits => collector.push(
                        FindingKind::DigitModId,
                        "mod.manifest".to_owned(),
                        Origin::Loose,
                        m.id.clone(),
                    ),
                    crate::mods::ModIdShape::Invalid => collector.push(
                        FindingKind::InvalidModId,
                        "mod.manifest".to_owned(),
                        Origin::Loose,
                        m.id.clone(),
                    ),
                }
                for version in &m.supports_game_versions {
                    if crate::mods::classify_supports_version(version)
                        == crate::mods::SupportsVersion::Broad
                    {
                        collector.push(
                            FindingKind::BroadSupportsVersion,
                            "mod.manifest".to_owned(),
                            Origin::Loose,
                            version.trim().to_owned(),
                        );
                    }
                }
                report.mod_id = Some(m.id);
            }
            _ => collector.push(
                FindingKind::MalformedManifest,
                "mod.manifest".to_owned(),
                Origin::Loose,
                String::new(),
            ),
        }
    } else {
        collector.push(
            FindingKind::MissingManifest,
            "mod.manifest".to_owned(),
            Origin::Loose,
            String::new(),
        );
    }

    // Loose files + Data/*.pak, plus localisation sources
    // under Localization/. Staging (`_stage/`) is export
    // scratch, never shipped, so it is not checked.
    let mut lang = LangKeys::default();
    let mut framework_evidence: BTreeMap<Framework, BTreeSet<String>> = BTreeMap::new();
    let mut files = Vec::new();
    crate::pak::collect_files(mod_dir, &mut files);
    files.sort();
    for file in &files {
        let Ok(rel) = file.strip_prefix(mod_dir) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if is_stage_rel(&rel) {
            continue;
        }
        if let Some(framework) = detect_framework_path(&rel) {
            framework_evidence
                .entry(framework)
                .or_default()
                .insert(rel.clone());
        }
        let Some(inner) = strip_data_prefix(&rel) else {
            // Not table data; may still define localisation keys.
            check_localization_file(&mut collector, &mut lang, file, &rel);
            continue;
        };
        if ends_with_ignore_case(&rel, ".pak") {
            // Only Data/*.pak mounts; a nested pak is inert.
            if inner.contains('/') {
                continue;
            }
            report.paks += 1;
            check_pak(
                &mut collector,
                &mut report,
                &mut lang,
                &mut framework_evidence,
                file,
                &rel,
            );
            continue;
        }
        report.loose_files += 1;
        // Unknown size is not zero size: a metadata failure
        // (file vanished mid-scan) must not classify as an
        // empty .tbl / truncated .dds.
        let size = std::fs::metadata(file).ok().map(|m| m.len());
        if let Some(kind) = size.and_then(|size| {
            classify_table_entry(inner, size).or_else(|| classify_texture_entry(inner, size))
        }) {
            collector.push(kind, rel.clone(), Origin::Loose, String::new());
        }
        if is_main_dds(inner) && size.is_none_or(|size| size >= DDS_HEADER_BYTES) {
            check_dds_header(
                &mut collector,
                file,
                size.unwrap_or(u64::MAX),
                rel.clone(),
                Origin::Loose,
            );
        }
        if is_table_xml(inner) {
            match std::fs::read(file) {
                Ok(bytes) => check_table_xml(
                    &mut collector,
                    &mut report,
                    &mut lang,
                    rel.clone(),
                    Origin::Loose,
                    &bytes,
                ),
                Err(e) => collector.push(
                    FindingKind::MalformedTableXml,
                    rel.clone(),
                    Origin::Loose,
                    format!("unreadable: {e}"),
                ),
            }
        }
    }

    report.frameworks = framework_evidence
        .into_iter()
        .map(|(framework, evidence)| FrameworkDependency {
            framework,
            evidence: evidence.into_iter().collect(),
        })
        .collect();
    lang.finish(&mut collector, &mut report);
    report.findings = collector.findings;
    // Cached key: the comparator form allocated two
    // location strings + lowercase copies per comparison.
    report
        .findings
        .sort_by_cached_key(|f| (f.severity(), f.location().to_ascii_lowercase(), f.kind));
    Ok(report)
}

/// `Data/<inner>` (any casing) -> `<inner>`; `None` outside `Data/`.
fn strip_data_prefix(rel: &str) -> Option<&str> {
    rel.get(..5)
        .filter(|p| p.eq_ignore_ascii_case("data/"))
        .map(|_| &rel[5..])
}

/// Header-check one loose main `.dds`: first 148 bytes only,
/// never the whole texture. An unreadable header is the same
/// warning class (the texture cannot be vetted), with the
/// read error as detail.
fn check_dds_header(
    collector: &mut Collector,
    file: &Path,
    size: u64,
    path: String,
    origin: Origin,
) {
    use std::io::Read as _;
    let mut bytes = Vec::with_capacity(DDS_DX10_HEADER_BYTES as usize);
    let read = std::fs::File::open(file)
        .and_then(|f| f.take(DDS_DX10_HEADER_BYTES).read_to_end(&mut bytes));
    match read {
        Ok(_) => {
            // A short read is the whole file (EOF), whatever
            // metadata said; a full prefix only bounds below.
            let total = if (bytes.len() as u64) < DDS_DX10_HEADER_BYTES {
                bytes.len() as u64
            } else {
                size.max(DDS_DX10_HEADER_BYTES)
            };
            if let Some(problems) = dds_header_problems(&bytes, total) {
                collector.push(FindingKind::InvalidDdsHeader, path, origin, problems);
            }
        }
        Err(e) => collector.push(
            FindingKind::InvalidDdsHeader,
            path,
            origin,
            format!("header unreadable: {e}"),
        ),
    }
}

fn check_pak(
    collector: &mut Collector,
    report: &mut ValidationReport,
    lang: &mut LangKeys,
    framework_evidence: &mut BTreeMap<Framework, BTreeSet<String>>,
    pak_path: &Path,
    pak_rel: &str,
) {
    let entries = match crate::pak::entry_index(pak_path) {
        Ok(entries) => entries,
        Err(e) => {
            collector.push(
                FindingKind::UnreadablePak,
                pak_rel.to_owned(),
                Origin::Loose,
                e.to_string(),
            );
            return;
        }
    };
    report.pak_entries += entries.len();
    for (inner, size) in &entries {
        if is_stage_inner(inner) {
            continue;
        }
        if let Some(framework) = detect_framework_path(inner) {
            framework_evidence
                .entry(framework)
                .or_default()
                .insert(format!("{pak_rel}:{inner}"));
        }
        if let Some(kind) =
            classify_table_entry(inner, *size).or_else(|| classify_texture_entry(inner, *size))
        {
            collector.push(
                kind,
                inner.clone(),
                Origin::Pak(pak_rel.to_owned()),
                String::new(),
            );
        }
    }
    // Decompress table XML whole and main-.dds headers as a
    // 148-byte prefix, in one pak pass; everything else stayed
    // central-directory data. A truncated .dds (<128 B) was
    // already flagged from the index and its prefix is the
    // whole entry, which dds_header_problems stays silent on.
    let keep = |name: &str| !is_stage_inner(name) && (is_table_xml(name) || is_main_dds(name));
    let limit = |name: &str| is_main_dds(name).then_some(DDS_DX10_HEADER_BYTES);
    match crate::pak::read_entries_filtered_partial(pak_path, keep, limit) {
        Ok((entries, failures)) => {
            // One corrupt entry warns alone; the rest of the
            // pak still gets its table/DDS checks.
            for (name, detail) in failures {
                collector.push(
                    FindingKind::UnreadablePak,
                    name,
                    Origin::Pak(pak_rel.to_owned()),
                    detail,
                );
            }
            for entry in entries {
                if is_main_dds(&entry.name) {
                    // Prefix length stands in for total size:
                    // under 148 it is the whole entry, at 148
                    // the entry is at least that long — exactly
                    // what the DX10 cut-off check needs.
                    if let Some(problems) =
                        dds_header_problems(&entry.data, entry.data.len() as u64)
                    {
                        collector.push(
                            FindingKind::InvalidDdsHeader,
                            entry.name,
                            Origin::Pak(pak_rel.to_owned()),
                            problems,
                        );
                    }
                } else {
                    check_table_xml(
                        collector,
                        report,
                        lang,
                        entry.name,
                        Origin::Pak(pak_rel.to_owned()),
                        &entry.data,
                    );
                }
            }
        }
        Err(e) => collector.push(
            FindingKind::UnreadablePak,
            pak_rel.to_owned(),
            Origin::Loose,
            format!("checked entries unreadable: {e}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pak::write_pak;
    use crate::util::temp_dir as temp;

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn manifest(dir: &Path, id: &str) {
        write(
            &dir.join("mod.manifest"),
            format!("<info><name>T</name><modid>{id}</modid></info>").as_bytes(),
        );
    }

    fn kinds(report: &ValidationReport) -> Vec<FindingKind> {
        report.findings.iter().map(|f| f.kind).collect()
    }

    #[test]
    fn classify_table_entries() {
        use FindingKind as K;
        let cases = [
            ("Libs/Tables/rpg/perk.tbl", 0, Some(K::EmptyVanillaTbl)),
            ("libs/tables/PERK.TBL", 0, Some(K::EmptyVanillaTbl)),
            ("Libs/Tables/rpg/perk__mymod.tbl", 0, Some(K::EmptyPatchTbl)),
            ("Libs/Tables/rpg/perk.tbl", 12, Some(K::BinaryTbl)),
            ("Libs/Tables/rpg/perk__mymod.tbl", 12, Some(K::BinaryTbl)),
            ("Libs/Tables/item.xml", 5, Some(K::VanillaTableOverride)),
            ("Libs/Tables/item__mymod.xml", 5, None),
            ("Libs/Tables/item.txt", 0, None),
            ("Libs/Storm/x.xml", 5, None),
            ("Scripts/x.tbl", 0, None),
        ];
        for (inner, size, want) in cases {
            assert_eq!(classify_table_entry(inner, size), want, "{inner} {size}");
        }
        assert!(is_patch_table_name("a/b__c.xml"));
        assert!(!is_patch_table_name("a/b.xml"));
        assert!(!is_patch_table_name("a__b/c.xml"));
        assert!(!is_patch_table_name("a/__c.xml"), "no table named");
        assert!(!is_patch_table_name("a/b__.xml"), "no mod named");
        assert!(!is_patch_table_name("a/__.tbl"));
        assert!(is_patch_table_name("a/b_c__d_e.tbl"));
    }

    #[test]
    fn validate_loose_and_pak_classes() {
        let dir = temp("validate-classes").join("mymod");
        manifest(&dir, "mymod");
        let tables = dir.join("Data/Libs/Tables/rpg");
        write(&tables.join("perk2perk_exclusivity.tbl"), b""); // crash class, loose
        write(&tables.join("perk__mymod.tbl"), b""); // info
        write(&tables.join("binary.tbl"), b"\x01\x02\x03"); // warning
        write(
            &tables.join("perk.xml"),
            b"<perks><perk id=\"\"/><perk id=\"x\"/></perks>", // override + dummy
        );
        write(
            &tables.join("item__mymod.xml"),
            b"<items><item id=\"a\"/></items>",
        );
        write(&tables.join("broken__mymod.xml"), b"<items><item></items>");
        // staging + non-Data files are not checked
        write(&dir.join("Data/_stage/Libs/Tables/staged.tbl"), b"");
        // A shipped _stage folder nested in the table tree is
        // content, not staging: its crash-class .tbl counts.
        write(&tables.join("_stage/nested.tbl"), b"");
        write(&dir.join("Libs/Tables/outside.tbl"), b"");
        let pak = dir.join("Data/mymod.pak");
        write_pak(
            &pak,
            &[
                ("Libs/Tables/rpg/loot.tbl".to_owned(), Vec::new()),
                ("Libs/Tables/rpg/loot__mymod.tbl".to_owned(), Vec::new()),
                ("Libs/Tables/buff.xml".to_owned(), b"<buffs/>".to_vec()),
                (
                    "Libs/Tables/buff__mymod.xml".to_owned(),
                    b"<buffs><buff id=\"\"/></buffs>".to_vec(),
                ),
                ("Scripts/x.lua".to_owned(), b"print(1)".to_vec()),
                // Staged scratch packed by accident: not checked.
                ("_stage/Libs/Tables/staged.tbl".to_owned(), Vec::new()),
            ],
        )
        .unwrap();

        let report = validate_mod_folder(&dir).unwrap();
        assert_eq!(report.mod_id.as_deref(), Some("mymod"));
        assert_eq!(report.paks, 1);
        assert_eq!(report.pak_entries, 6);
        assert_eq!(report.table_xml_checked, 5);
        assert!(report.has_errors());
        // sorted: errors first, then warnings, then info
        let severities: Vec<Severity> = report.findings.iter().map(Finding::severity).collect();
        let mut sorted = severities.clone();
        sorted.sort();
        assert_eq!(severities, sorted);
        for want in [
            FindingKind::EmptyVanillaTbl,
            FindingKind::EmptyPatchTbl,
            FindingKind::BinaryTbl,
            FindingKind::VanillaTableOverride,
            FindingKind::DummyEmptyIdRow,
            FindingKind::MalformedTableXml,
        ] {
            assert!(kinds(&report).contains(&want), "missing {want:?}");
        }
        // loose + pak + shipped-nested-_stage crash class
        assert_eq!(
            kinds(&report)
                .iter()
                .filter(|k| **k == FindingKind::EmptyVanillaTbl)
                .count(),
            3
        );
        let pak_finding = report
            .findings
            .iter()
            .find(|f| f.location() == "Data/mymod.pak:Libs/Tables/rpg/loot.tbl")
            .unwrap();
        assert_eq!(pak_finding.severity(), Severity::Error);
        let json: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
        assert_eq!(json["modId"], "mymod");
        assert!(json["errors"].as_u64().unwrap() >= 2);
        assert!(report.to_text().contains("FAIL"));
    }

    #[test]
    fn validate_clean_and_manifest_problems() {
        let dir = temp("validate-clean").join("clean_mod");
        manifest(&dir, "clean_mod");
        write(
            &dir.join("Data/Libs/Tables/item__clean_mod.xml"),
            b"<items><item id=\"a\"/></items>",
        );
        let report = validate_mod_folder(&dir).unwrap();
        assert!(report.findings.is_empty(), "{:?}", report.findings);
        assert!(!report.has_errors());
        assert!(report.to_text().contains("OK"));

        let bare = temp("validate-bare").join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        let report = validate_mod_folder(&bare).unwrap();
        assert_eq!(kinds(&report), [FindingKind::MissingManifest]);
        assert!(report.has_errors());

        let bad = temp("validate-bad-manifest").join("bad");
        write(&bad.join("mod.manifest"), b"<info><modid></modid>");
        let report = validate_mod_folder(&bad).unwrap();
        assert_eq!(kinds(&report), [FindingKind::MalformedManifest]);

        let odd = temp("validate-odd-id").join("odd");
        manifest(&odd, "OddMod1");
        let report = validate_mod_folder(&odd).unwrap();
        assert_eq!(kinds(&report), [FindingKind::InvalidModId]);
        assert_eq!(report.mod_id.as_deref(), Some("OddMod1"));
        assert!(!report.has_errors(), "warnings alone are not errors");

        let Err(e) = validate_mod_folder(&dir.join("nope")) else {
            panic!("missing folder must error");
        };
        assert!(e.to_string().contains("not a mod folder"), "{e}");
    }

    #[test]
    fn validate_broad_supports_warns_never_errors() {
        for (supports, broad) in [
            ("1.*", true),
            ("*", true),
            ("1.5*", false),
            ("1.5.*", false),
        ] {
            let dir = temp("validate-supports").join("m");
            write(
                &dir.join("mod.manifest"),
                format!(
                    "<kcd_mod><info><name>T</name><modid>m</modid></info><supports><version>{supports}</version></supports></kcd_mod>"
                )
                .as_bytes(),
            );
            let report = validate_mod_folder(&dir).unwrap();
            assert_eq!(
                kinds(&report).contains(&FindingKind::BroadSupportsVersion),
                broad,
                "{supports}: {:?}",
                report.findings
            );
            assert_eq!(report.count(Severity::Error), 0, "{supports}");
            let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        }
    }

    #[test]
    fn validate_digit_modid_warns_never_errors() {
        for (id, digit) in [("my_mod", false), ("zfast_forward_r3", true)] {
            let dir = temp("validate-digit-modid").join("m");
            manifest(&dir, id);
            let report = validate_mod_folder(&dir).unwrap();
            assert_eq!(
                kinds(&report).contains(&FindingKind::DigitModId),
                digit,
                "{id}: {:?}",
                report.findings
            );
            assert_eq!(report.count(Severity::Error), 0, "{id}");
            let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        }
    }

    #[test]
    fn validate_unreadable_pak_and_dedupe() {
        let dir = temp("validate-pak").join("m");
        manifest(&dir, "m");
        write(&dir.join("Data/broken.pak"), b"not a zip at all");
        // write_pak refuses duplicate entries; craft the raw
        // zip a foreign tool could ship instead.
        {
            use std::io::Write as _;
            let file = std::fs::File::create(dir.join("Data/dup.pak")).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            for name in ["Libs/Tables/a.tbl", "libs/tables/A.TBL"] {
                zip.start_file(name, opts).unwrap();
                zip.write_all(b"").unwrap();
            }
            zip.finish().unwrap();
        };
        let report = validate_mod_folder(&dir).unwrap();
        assert_eq!(
            kinds(&report)
                .iter()
                .filter(|k| **k == FindingKind::UnreadablePak)
                .count(),
            1
        );
        assert_eq!(
            kinds(&report)
                .iter()
                .filter(|k| **k == FindingKind::EmptyVanillaTbl)
                .count(),
            1,
            "case-variant duplicate entries dedupe to one finding"
        );
    }

    fn lang_table(keys: &[&str]) -> Vec<u8> {
        let rows: String = keys
            .iter()
            .map(|k| format!("<Row><Cell>{k}</Cell><Cell>{k}</Cell><Cell>text</Cell></Row>"))
            .collect();
        format!("<Table>{rows}</Table>").into_bytes()
    }

    #[test]
    fn validate_lang_keys_missing_and_unused() {
        let dir = temp("validate-lang").join("langmod");
        manifest(&dir, "langmod");
        write(
            &dir.join("Data/Libs/Tables/item__langmod.xml"),
            b"<items>\
              <item id=\"a\" UIName=\"nm_present\" UIDesc=\"in_missing\" UIInfo=\"info_missing\">\
                <Text StringName=\"menu_missing\"/></item>\
              <item id=\"b\" uiname=\"nm_present\" Desc=\"literal text here\" UIDesc=\"\"/>\
              </items>",
        );
        write_pak(
            &dir.join("Data/langmod.pak"),
            &[(
                "Libs/Tables/perk__langmod.xml".to_owned(),
                b"<perks><perk perk_id=\"p\" perk_ui_name=\"nm_packed_missing\" \
                  perk_ui_desc=\"nm_present\"/></perks>"
                    .to_vec(),
            )],
        )
        .unwrap();
        // Defined: English text pak + loose German source folder.
        write_pak(
            &dir.join("Localization/English_xml.pak"),
            &[
                (
                    "english_xml__langmod.xml".to_owned(),
                    lang_table(&["nm_present", "xx_unused_en", "nm_vanilla_override"]),
                ),
                ("notes.txt".to_owned(), b"not a table".to_vec()),
            ],
        )
        .unwrap();
        write(
            &dir.join("Localization/German_xml/text__langmod.xml"),
            &lang_table(&["nm_present", "xx_unused_de"]),
        );
        // Not text localisation: the voice pak and Dialog/ XML
        // must not satisfy references.
        write_pak(
            &dir.join("Localization/English.pak"),
            &[("text.xml".to_owned(), lang_table(&["in_missing"]))],
        )
        .unwrap();
        write(
            &dir.join("Localization/Dialog/loose.xml"),
            &lang_table(&["info_missing"]),
        );

        let report = validate_mod_folder(&dir).unwrap();
        assert!(!report.has_errors(), "{:?}", report.findings);
        assert_eq!(report.lang_keys_referenced, 5);
        assert_eq!(report.lang_keys_defined, 4);

        let missing: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|f| f.kind == FindingKind::MissingLangKey)
            .collect();
        assert_eq!(missing.len(), 2, "{:?}", report.findings);
        assert!(missing.iter().all(|f| f.severity() == Severity::Warning));
        let loose = missing
            .iter()
            .find(|f| f.location() == "Data/Libs/Tables/item__langmod.xml")
            .unwrap();
        assert_eq!(
            loose.detail,
            "3 key(s): in_missing, info_missing, menu_missing"
        );
        let packed = missing
            .iter()
            .find(|f| f.location() == "Data/langmod.pak:Libs/Tables/perk__langmod.xml")
            .unwrap();
        assert_eq!(packed.detail, "1 key(s): nm_packed_missing");

        let unused: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|f| f.kind == FindingKind::UnusedLangKey)
            .collect();
        assert_eq!(unused.len(), 2, "{:?}", report.findings);
        assert!(unused.iter().all(|f| f.severity() == Severity::Info));
        let en = unused
            .iter()
            .find(|f| f.location() == "Localization/English_xml.pak:english_xml__langmod.xml")
            .unwrap();
        assert_eq!(en.detail, "2 key(s): nm_vanilla_override, xx_unused_en");
        let de = unused
            .iter()
            .find(|f| f.location() == "Localization/German_xml/text__langmod.xml")
            .unwrap();
        assert_eq!(de.detail, "1 key(s): xx_unused_de");

        let json: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
        assert_eq!(json["langKeysReferenced"], 5);
        assert_eq!(json["langKeysDefined"], 4);
        assert!(report
            .to_text()
            .contains("5 localisation key(s) referenced, 4 defined"));
    }

    #[test]
    fn validate_lang_keys_no_localisation_unreadable_and_clean() {
        // References but no localisation at all: warning only
        // (base game may provide the keys), never an error,
        // and the sampled detail caps long key lists.
        let dir = temp("validate-lang-none").join("bare_lang");
        manifest(&dir, "bare_lang");
        let items: String = (0..10)
            .map(|i| format!("<item id=\"i{i}\" UIName=\"nm_missing_{i}\"/>"))
            .collect();
        write(
            &dir.join("Data/Libs/Tables/item__bare_lang.xml"),
            format!("<items>{items}</items>").as_bytes(),
        );
        let report = validate_mod_folder(&dir).unwrap();
        assert_eq!(kinds(&report), [FindingKind::MissingLangKey]);
        assert!(!report.has_errors());
        assert_eq!(report.lang_keys_defined, 0);
        assert!(report.findings[0]
            .detail
            .starts_with("10 key(s): nm_missing_0"));
        assert!(report.findings[0].detail.ends_with("(+2 more)"));

        // Unreadable text pak: error class, and its keys do
        // not silently satisfy the reference.
        let dir = temp("validate-lang-badpak").join("badpak");
        manifest(&dir, "badpak");
        write(
            &dir.join("Data/Libs/Tables/item__badpak.xml"),
            b"<items><item id=\"a\" UIName=\"nm_x\"/></items>",
        );
        write(&dir.join("Localization/English_xml.pak"), b"not a zip");
        let report = validate_mod_folder(&dir).unwrap();
        assert!(kinds(&report).contains(&FindingKind::UnreadablePak));
        assert!(kinds(&report).contains(&FindingKind::MissingLangKey));
        assert!(report.has_errors());

        // Defined (loose source) + referenced: fully clean.
        let dir = temp("validate-lang-clean").join("clean_lang");
        manifest(&dir, "clean_lang");
        write(
            &dir.join("Data/Libs/Tables/item__clean_lang.xml"),
            b"<items><item id=\"a\" UIName=\"nm_ok\" UIDesc=\"in_ok\"/></items>",
        );
        write(
            &dir.join("Localization/English_xml/text__clean_lang.xml"),
            &lang_table(&["nm_ok", "in_ok"]),
        );
        let report = validate_mod_folder(&dir).unwrap();
        assert!(report.findings.is_empty(), "{:?}", report.findings);
        assert_eq!(report.lang_keys_referenced, 2);
        assert_eq!(report.lang_keys_defined, 2);
    }

    #[test]
    fn detect_framework_paths() {
        use Framework as F;
        let cases = [
            ("SoundFramework/pack.ini", Some(F::Sound)),
            ("Data/SoundFramework/Sub/PACK.INI", Some(F::Sound)),
            ("soundframework/readme.txt", None),
            ("Other/pack.ini", None),
            ("Libs/Animations/human__mymod.adb", Some(F::Animation)),
            ("Data/clipswaps__mymod.xml", Some(F::Animation)),
            ("x/y_controllerdefs__mymod.xml", Some(F::Animation)),
            // Whole-database .adb and plain patch tables are
            // ordinary mod content, not framework patches.
            ("Libs/Animations/human.adb", None),
            ("Libs/Tables/item__mymod.xml", None),
            ("clipswaps.xml", None),
            ("__mymod.adb", None),
            ("human__.adb", None),
        ];
        for (path, want) in cases {
            assert_eq!(detect_framework_path(path), want, "{path}");
        }
    }

    #[test]
    fn validate_reports_framework_dependencies() {
        // Loose Sound pack + packed Animation patch: both
        // reported with exact evidence, neither is a finding
        // (no error, exit stays clean), text + JSON carry the
        // links. A whole-database .adb does not match.
        let dir = temp("validate-frameworks").join("fwmod");
        manifest(&dir, "fwmod");
        write(&dir.join("SoundFramework/voices.ini"), b"[pack]\n");
        write(&dir.join("Data/Libs/Animations/human.adb"), b"<adb/>");
        write_pak(
            &dir.join("Data/fwmod.pak"),
            &[
                (
                    "Libs/Animations/human__fwmod.adb".to_owned(),
                    b"<adb/>".to_vec(),
                ),
                (
                    "Libs/Animations/clipswaps__fwmod.xml".to_owned(),
                    b"<x/>".to_vec(),
                ),
            ],
        )
        .unwrap();
        let report = validate_mod_folder(&dir).unwrap();
        assert!(!report.has_errors(), "{:?}", report.findings);
        assert_eq!(report.frameworks.len(), 2, "{:?}", report.frameworks);
        assert_eq!(report.frameworks[0].framework, Framework::Sound);
        assert_eq!(report.frameworks[0].evidence, ["SoundFramework/voices.ini"]);
        assert_eq!(report.frameworks[1].framework, Framework::Animation);
        assert_eq!(
            report.frameworks[1].evidence,
            [
                "Data/fwmod.pak:Libs/Animations/clipswaps__fwmod.xml",
                "Data/fwmod.pak:Libs/Animations/human__fwmod.adb",
            ]
        );
        let text = report.to_text();
        assert!(text.contains("dependency [sound-framework]"), "{text}");
        assert!(text.contains("mods/3981"), "{text}");
        let json: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
        assert_eq!(json["frameworks"][0]["kind"], "sound-framework");
        assert_eq!(
            json["frameworks"][1]["evidence"].as_array().unwrap().len(),
            2
        );

        // Plain mod: no dependencies, empty JSON array.
        let dir = temp("validate-no-frameworks").join("plain");
        manifest(&dir, "plain");
        let report = validate_mod_folder(&dir).unwrap();
        assert!(report.frameworks.is_empty());
        let json: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
        assert_eq!(json["frameworks"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn validate_flags_truncated_main_dds_only() {
        // Loose + packed main .dds under a header: warning.
        // Split parts and a header-sized main: silent (parts
        // are payload; a parts-only mip override is legal).
        assert_eq!(
            classify_texture_entry("Libs/UI/x.dds", 127),
            Some(FindingKind::TruncatedDds)
        );
        assert_eq!(classify_texture_entry("Libs/UI/x.DDS", 128), None);
        assert_eq!(classify_texture_entry("Libs/UI/x.dds.1", 4), None);
        assert_eq!(classify_texture_entry("Libs/UI/x.dds.a", 4), None);

        let dir = temp("validate-truncated-dds").join("texmod");
        manifest(&dir, "texmod");
        write(&dir.join("Data/Libs/UI/loose.dds"), b"DDS ");
        write(&dir.join("Data/Libs/UI/part.dds.1"), b"mip!");
        write_pak(
            &dir.join("Data/texmod.pak"),
            &[
                ("Libs/UI/packed.dds".to_owned(), vec![0u8; 64]),
                ("Libs/UI/whole.dds".to_owned(), dds_header(0)),
            ],
        )
        .unwrap();
        let report = validate_mod_folder(&dir).unwrap();
        let truncated: Vec<&str> = report
            .findings
            .iter()
            .filter(|f| f.kind == FindingKind::TruncatedDds)
            .map(|f| f.path.as_str())
            .collect();
        assert_eq!(truncated, ["Data/Libs/UI/loose.dds", "Libs/UI/packed.dds"]);
        assert!(!report.has_errors(), "warning only: {:?}", report.findings);
    }

    /// A minimal valid main-.dds header (64x64 DXT1, full mip
    /// chain) plus `payload` bytes after it.
    fn dds_header(payload: usize) -> Vec<u8> {
        let mut b = vec![0u8; 128 + payload];
        b[..4].copy_from_slice(b"DDS ");
        let put = |b: &mut [u8], off: usize, v: u32| {
            b[off..off + 4].copy_from_slice(&v.to_le_bytes());
        };
        put(&mut b, 4, 124); // header size
        put(&mut b, 8, 0x2_0000); // DDSD_MIPMAPCOUNT
        put(&mut b, 12, 64); // height
        put(&mut b, 16, 64); // width
        put(&mut b, 28, 7); // mips: 64..1
        put(&mut b, 76, 32); // pixel-format size
        put(&mut b, 80, 0x4); // DDPF_FOURCC
        b[84..88].copy_from_slice(b"DXT1");
        b
    }

    #[test]
    fn validate_flags_invalid_dds_headers_loose_and_pak() {
        // Unit shapes first: valid + NPOT pass, each lying
        // field is named, under-a-header stays silent (the
        // truncated finding owns it).
        let valid = dds_header(64);
        assert_eq!(dds_header_problems(&valid, valid.len() as u64), None);
        let mut npot = dds_header(0);
        npot[12..16].copy_from_slice(&100u32.to_le_bytes());
        npot[16..20].copy_from_slice(&37u32.to_le_bytes());
        npot[28..32].copy_from_slice(&7u32.to_le_bytes());
        assert_eq!(dds_header_problems(&npot, 128), None, "NPOT is legal");
        assert_eq!(dds_header_problems(b"DDS ", 4), None);
        let mut bad = dds_header(0);
        bad[..4].copy_from_slice(b"PNG ");
        bad[28..32].copy_from_slice(&99u32.to_le_bytes());
        let problems = dds_header_problems(&bad, 128).unwrap();
        assert!(problems.contains("bad magic"), "{problems}");
        assert!(problems.contains("mip count 99"), "{problems}");
        let mut dx10 = dds_header(0);
        dx10[84..88].copy_from_slice(b"DX10");
        assert!(dds_header_problems(&dx10, 128)
            .unwrap()
            .contains("DX10 header cut off"));
        // Unused fields stay unflagged: mip count without
        // DDSD_MIPMAPCOUNT, and a DX10-looking union without
        // DDPF_FOURCC, are both legal headers.
        let mut unused = dds_header(0);
        unused[8..12].copy_from_slice(&0u32.to_le_bytes());
        unused[28..32].copy_from_slice(&99u32.to_le_bytes());
        unused[80..84].copy_from_slice(&0x41u32.to_le_bytes()); // DDPF_RGB|ALPHAPIXELS
        unused[84..88].copy_from_slice(b"DX10");
        assert_eq!(dds_header_problems(&unused, 128), None);
        let mut dx10_full = dds_header(20);
        dx10_full[84..88].copy_from_slice(b"DX10");
        dx10_full[128..132].copy_from_slice(&71u32.to_le_bytes());
        assert_eq!(dds_header_problems(&dx10_full, 148), None);

        // Loose + pak through the folder scan; split parts with
        // garbage are payload and stay silent, a valid packed
        // texture (payload beyond the prefix) is silent too.
        let dir = temp("validate-dds-header").join("texmod");
        manifest(&dir, "texmod");
        let mut loose_bad = dds_header(0);
        loose_bad[16..20].copy_from_slice(&0u32.to_le_bytes());
        write(&dir.join("Data/Libs/UI/loose_bad.dds"), &loose_bad);
        write(&dir.join("Data/Libs/UI/good.dds"), &dds_header(4096));
        write(&dir.join("Data/Libs/UI/good.dds.a"), &[0u8; 200]);
        let mut packed_bad = dds_header(0);
        packed_bad[76..80].copy_from_slice(&16u32.to_le_bytes());
        write_pak(
            &dir.join("Data/texmod.pak"),
            &[
                ("Libs/UI/packed_bad.dds".to_owned(), packed_bad),
                ("Libs/UI/packed_good.dds".to_owned(), dds_header(8192)),
                ("Libs/UI/packed_part.dds.1".to_owned(), vec![0u8; 200]),
            ],
        )
        .unwrap();
        let report = validate_mod_folder(&dir).unwrap();
        let invalid: Vec<(&str, &str)> = report
            .findings
            .iter()
            .filter(|f| f.kind == FindingKind::InvalidDdsHeader)
            .map(|f| (f.path.as_str(), f.detail.as_str()))
            .collect();
        assert_eq!(invalid.len(), 2, "{:?}", report.findings);
        assert!(invalid
            .iter()
            .any(|(p, d)| p.ends_with("loose_bad.dds") && d.contains("zero dimension")));
        assert!(invalid
            .iter()
            .any(|(p, d)| *p == "Libs/UI/packed_bad.dds" && d.contains("pixel-format size 16")));
        assert!(!report.has_errors(), "warning only: {:?}", report.findings);
        assert!(report.to_json().contains("invalid-dds-header"));
    }

    #[test]
    fn parse_validate_args_shapes() {
        let args = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            parse_validate_args(&args(&["Mods/x"])),
            Some((PathBuf::from("Mods/x"), false))
        );
        assert_eq!(
            parse_validate_args(&args(&["Mods/x", "--json"])),
            Some((PathBuf::from("Mods/x"), true))
        );
        assert_eq!(
            parse_validate_args(&args(&["--json", "Mods/x"])),
            Some((PathBuf::from("Mods/x"), true))
        );
        assert_eq!(parse_validate_args(&args(&[])), None);
        assert_eq!(parse_validate_args(&args(&["--json"])), None);
        assert_eq!(parse_validate_args(&args(&["a", "b"])), None);
        assert_eq!(parse_validate_args(&args(&["a", "--yaml"])), None);
        assert_eq!(parse_validate_args(&args(&["a", "--json", "--json"])), None);
        assert_eq!(
            parse_validate_args(&args(&["--", "-weird"])),
            Some((PathBuf::from("-weird"), false))
        );
        assert_eq!(
            parse_validate_args(&args(&["--json", "--", "-weird"])),
            Some((PathBuf::from("-weird"), true))
        );
    }
}
