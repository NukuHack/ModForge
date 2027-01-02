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
//! `.gfx` / `.bk2` movies are header-checked too (signature,
//! declared length, dimensions/frame rate, audio descriptors):
//! only a 4 KiB prefix is read, loose or pak, nothing decoded —
//! see `modforge_parse::movie`.
//!
//! Main `.dds` textures are header-checked too (magic, header
//! sizes, non-zero dimensions, a mip count the dimensions can
//! hold, DX10 extension present): only the first 148 bytes are
//! read, loose or pak, never the whole texture. Split sets
//! are then checked for internal consistency (main payload
//! is a mip-chain tail, parts are their mip's exact size, no
//! inert/extra parts, a shipped alpha companion is valid at
//! the colour dimensions) — see [`dds_sets`] for what is
//! deliberately not flagged (partial vanilla overrides,
//! NPOT, absent alpha).
//!
//! Nothing is rewritten: the checker only reports (an
//! in-place fix offer is roadmap).
//! The table classification itself ([`classify_table_entry`],
//! [`is_patch_table_name`]) is shared with export, mod merge
//! and the conflict checker so the three cannot drift apart.

mod dds_sets;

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
    let file = rel.rsplit(['/', '\\']).next().unwrap_or(rel);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    // Both sides named: `__mod.xml` has no table and
    // `table__.xml` no mod — neither is a patch, and calling
    // them one hid a vanilla override from the checker,
    // excluded it from conflicts, and made export generate
    // a .tbl shadow beside it.
    stem.rsplit_once("__")
        .is_some_and(|(table, suffix)| !table.is_empty() && !suffix.is_empty())
}

/// The `__<suffix>` of a patch-shaped file name, when both
/// sides are named (see [`is_patch_table_name`]).
fn patch_suffix(rel: &str) -> Option<&str> {
    let file = rel.rsplit(['/', '\\']).next().unwrap_or(rel);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    stem.rsplit_once("__")
        .filter(|(base, suffix)| !base.is_empty() && !suffix.is_empty())
        .map(|(_, suffix)| suffix)
}

/// Destination inner path for a patch-table `.tbl` carried
/// into a mod whose id is `mod_id`: `<table>__<old>.tbl`
/// under `Libs/Tables/` renames to `<table>__<mod_id>.tbl`
/// (the game only loads the `__<modid>` shape, so a shadow
/// or binary patch table keeping a source mod's suffix is
/// inert — merge/export rename it, content untouched).
/// `None` when no rename applies: not a `.tbl` in the table
/// tree, vanilla-named (no `__` suffix — the 0-byte crash
/// class, never generated or renamed into a patch), or the
/// suffix already is the modid (case-insensitive).
#[must_use]
pub fn patch_tbl_renamed(inner: &str, mod_id: &str) -> Option<String> {
    if !in_tables(inner) || !ends_with_ignore_case(inner, ".tbl") {
        return None;
    }
    let suffix = patch_suffix(inner)?;
    if suffix.eq_ignore_ascii_case(mod_id) {
        return None;
    }
    let normalized = inner.replace('\\', "/");
    let (dir, file) = normalized
        .rfind('/')
        .map_or(("", normalized.as_str()), |i| {
            (&normalized[..=i], &normalized[i + 1..])
        });
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let (table, _) = stem.rsplit_once("__")?;
    Some(format!("{dir}{table}__{mod_id}.tbl"))
}

/// Vanilla localisation stems a mod may override wholesale
/// (the aa_uk_spelling shape: the whole English table set).
/// Anything else `text_*.xml` without a `__<modid>` suffix
/// looks like a patch the game will not load. The list is
/// the observed vanilla set; an unlisted vanilla stem
/// would warn — a warning, never a block.
const VANILLA_LOC_STEMS: &[&str] = &[
    "text_rich_presence",
    "text_ui_dialog",
    "text_ui_ingame",
    "text_ui_items",
    "text_ui_menu",
    "text_ui_menus",
    "text_ui_minigames",
    "text_ui_misc",
    "text_ui_quest",
    "text_ui_soul",
    "text_ui_tutorials",
];

/// True when a localisation XML name looks like a patch
/// that will not load for `mod_id`: a `__<suffix>` that is
/// not the modid, or a non-vanilla `text_*.xml` stem
/// (single-underscore `text_<modid>.xml` included), or the
/// `<Language>_xml_<name>.xml` shape old mods shipped.
/// Vanilla-named overrides and correct `text*__<modid>`
/// patches pass; non-`text_` names (`kcd2.xml`) are not
/// this checker's business.
fn localization_patch_mismatch(file: &str, mod_id: &str) -> bool {
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
    if !ends_with_ignore_case(name, ".xml") {
        return false;
    }
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    if let Some(suffix) = patch_suffix(name) {
        return !suffix.eq_ignore_ascii_case(mod_id);
    }
    if crate::util::contains_ignore_case(stem, "_xml_") {
        return true;
    }
    stem.get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("text_"))
        && !VANILLA_LOC_STEMS
            .iter()
            .any(|vanilla| stem.eq_ignore_ascii_case(vanilla))
}

/// True for a path inside the table tree (pak-entry namespace,
/// `/` separators, case-insensitive like the game FS).
fn in_tables(inner: &str) -> bool {
    inner.get(.."libs/tables/".len()).is_some_and(|p| {
        p.eq_ignore_ascii_case("libs/tables/") || p.eq_ignore_ascii_case(r"libs\tables\")
    })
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
/// detail; `None` = nothing to flag. The check itself is
/// the typed set unit's ([`crate::tex::set::header_problems`],
/// shared with preview/CLI format detection); this keeps
/// the validator's public name.
#[must_use]
pub fn dds_header_problems(bytes: &[u8], total_size: u64) -> Option<String> {
    crate::tex::set::header_problems(bytes, total_size)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, const_enum::VariantName)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, const_enum::VariantName)]
#[name_case = "kebab-case"]
pub enum FindingKind {
    /// 0-byte vanilla-named `.tbl`: startup crash risk.
    EmptyVanillaTbl,
    /// 0-byte `__<mod>` patch `.tbl`: the generated shadow.
    EmptyPatchTbl,
    /// Non-empty `.tbl`: export does not pack it loose.
    BinaryTbl,
    /// Non-empty `.tbl` whose version-3 structure is
    /// inconsistent (header/row/string-blob sizes do not
    /// add up): the game database loader would reject it.
    /// An unknown format version is not this — unknown is
    /// not proven broken.
    InvalidBinaryTbl,
    /// Vanilla-named table XML: whole-table override.
    VanillaTableOverride,
    /// Table XML row(s) with an empty identity id
    /// (official-tool template placeholders).
    DummyEmptyIdRow,
    /// Scripts under `Scripts/Mods/` but no entry point
    /// `Scripts/Mods/<modid>.lua`: the game auto-runs
    /// only that file, so no Lua in the mod runs.
    MissingLuaEntryPoint,
    /// Table XML that does not parse as one XML document.
    MalformedTableXml,
    /// Row tag(s) belonging to another table class inside
    /// this table XML (`<perk>` rows inside `<buffs>` in
    /// `buff__<mod>.xml`): the game database loader rejects
    /// the whole table ("Database system error — File
    /// already exists", seen 2026-12-25 after manual pak
    /// surgery merged two paks by hand).
    ForeignTableRow,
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
    /// More than one top-level `Data/*.pak`: the game loads
    /// them all, Steam Workshop allows a single Data pak.
    /// Warning, not error — point at pak merge.
    MultipleDataPaks,
    /// Split-DDS set whose shipped parts do not add up
    /// (tail/part arithmetic, inert or extra parts, broken
    /// alpha companion). Warning: the base game or another
    /// pak may supply missing parts.
    IncompleteDdsSet,
    /// Patch table `<table>__<suffix>.xml` whose suffix is
    /// not the manifest modid: the game only applies
    /// `<table>__<modid>` patches (game log, 2026-12-24),
    /// so this table silently never applies.
    PatchTableSuffixMismatch,
    /// STORM patch `storm__<suffix>.xml` whose suffix is
    /// not the manifest modid: the game only loads
    /// `storm__<modid>` (same `__<modid>` rule), so its
    /// tasks/contexts silently never run.
    StormSuffixMismatch,
    /// Localisation file that looks like a patch but the
    /// game will not load it: `text*__<suffix>.xml` with
    /// suffix != modid, a single-underscore
    /// `text_<modid>.xml`, or a non-vanilla `text_*.xml`
    /// stem. Only `text*__<modid>.xml` patches load (game
    /// log, 2026-12-24); vanilla-named overrides
    /// (`text_ui_items.xml` …) are a different mechanism
    /// and pass.
    LocalizationPatchMismatch,
    /// Same inner path in several Data paks of one mod:
    /// the game opens paks lexicographically and the last
    /// copy wins, earlier copies are silently shadowed.
    ShadowedPakEntry,
    /// `//`/`#` comments in a shipped `.cfg`: not valid
    /// CryEngine cfg syntax, the game logs an error per
    /// line and ignores it. Save rewrites them as `;`.
    InvalidCfgComment,
    /// Sound Framework pack INI problem: missing referenced
    /// file/recording/text key, out-of-range or unknown
    /// field (named in the detail). Warning: another mod
    /// or the base game may provide what this mod lacks,
    /// and upstream docs move.
    SoundPackProblem,
    /// Animation Framework patch problem: clipswaps /
    /// controllerdefs / patch `.adb` shape, suffix or
    /// Mode (named in the detail).
    AnimationPatchProblem,
    /// Split Data-pak set (`<stem>-part<N>.pak`) is
    /// incomplete or inconsistent: missing part0, a gap,
    /// mixed index widths, or the unsplit `<stem>.pak`
    /// shipping beside its parts (detail names it).
    IncompletePakSplit,
    /// Native `.asi`/DLL binary shipped in a data mod:
    /// inert inside a pak or mod folder (ASI plugins load
    /// only beside the loader in `Bin/<build>/`, KCSE DLLs
    /// only under `KCSE/Plugins/`), and game-version
    /// fragile wherever it does load.
    NativeBinary,
    /// `.gfx` / `.bk2` whose header cannot describe a movie
    /// (wrong signature, truncated, declared length mismatch,
    /// zero dimensions/frame rate, unknown revision, audio
    /// descriptors/frame index past EOF). Warning: header
    /// metadata only was read, nothing decoded.
    InvalidMovieHeader,
    /// `CrCh` model/animation file (`.cgf`/`.skin`/`.caf`/
    /// `.dba`/…) whose chunk table cannot describe the
    /// file: wrong magic, truncated header/table, chunk
    /// payloads past EOF or overlapping the table/each
    /// other, duplicate chunk ids. Warning: only the
    /// chunk table was read, no geometry decoded, and an
    /// unknown version word alone is not flagged.
    InvalidChunkTable,
    /// `.jpg`/`.jpeg` whose DQT (quantization table)
    /// segment is invalid: table id/precision out of
    /// range or a component referencing one. Warning,
    /// never error: the base game itself ships such a
    /// file, and the preview repairs the header in
    /// memory; strict decoders refuse it.
    InvalidImageHeader,
    /// Table XML row violates the `.xsd` schema the mod
    /// ships (or the document declares): missing required
    /// attribute, bad typed value, undeclared child.
    /// Detail names schema, row and attribute.
    SchemaViolation,
    /// Attribute not declared in the shipped schema.
    /// Warning: schemas lag the game (vanilla rows carry
    /// attributes item.xsd omits), so this is a prompt to
    /// check, not proof of a broken row.
    SchemaUnknownAttribute,
    /// `zzz_<modid>_loose.pak` pak-priority naming
    /// (loose overrides load last): the zzz-wins claim is
    /// a lexicographic pak-order inference, unproven in
    /// game. Detail names the interactions present:
    /// patch tables inside it, split parts, and the
    /// multiple-Data-paks/Workshop shape.
    LooseOverridesPak,
}

impl FindingKind {
    #[must_use]
    pub const fn severity(self) -> Severity {
        match self {
            Self::EmptyVanillaTbl
            | Self::InvalidBinaryTbl
            | Self::MalformedTableXml
            | Self::ForeignTableRow
            | Self::MissingManifest
            | Self::MalformedManifest
            | Self::SchemaViolation
            | Self::UnreadablePak => Severity::Error,
            Self::BinaryTbl
            | Self::VanillaTableOverride
            | Self::DummyEmptyIdRow
            | Self::InvalidModId
            | Self::DigitModId
            | Self::BroadSupportsVersion
            | Self::MissingLangKey
            | Self::MultipleDataPaks
            | Self::TruncatedDds
            | Self::InvalidDdsHeader
            | Self::IncompleteDdsSet
            | Self::PatchTableSuffixMismatch
            | Self::StormSuffixMismatch
            | Self::LocalizationPatchMismatch
            | Self::ShadowedPakEntry
            | Self::MissingLuaEntryPoint
            | Self::InvalidCfgComment
            | Self::NativeBinary
            | Self::IncompletePakSplit
            | Self::SoundPackProblem
            | Self::AnimationPatchProblem
            | Self::SchemaUnknownAttribute
            | Self::LooseOverridesPak
            | Self::InvalidMovieHeader
            | Self::InvalidChunkTable
            | Self::InvalidImageHeader => Severity::Warning,
            Self::EmptyPatchTbl | Self::UnusedLangKey => Severity::Info,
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
            Self::InvalidBinaryTbl => {
                "binary .tbl is structurally broken (detail names the inconsistency); the game database loader would reject this table — regenerate it or drop it in favour of the XML"
            }
            Self::VanillaTableOverride => {
                "vanilla-named table XML overrides the whole vanilla table (not a __<mod> patch)"
            }
            Self::DummyEmptyIdRow => {
                "empty-id template row(s) (official-tool placeholders): ModForge ignores them on load, merge and export — clean them up so other tools do not ship them"
            }
            Self::MissingLuaEntryPoint => {
                "no Lua entry point: the game auto-runs only Scripts/Mods/<modid>.lua, so none of this mod's scripts run — add that file (merge generates a loader; renaming a mod renames its entry script on export)"
            }
            Self::MalformedTableXml => "table XML does not parse as one XML document",
            Self::ForeignTableRow => {
                "row tag(s) from another table class inside this table XML; \
                 the game database loader rejects the table — move those rows \
                 to their own table file"
            }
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
            Self::IncompleteDdsSet => {
                "split-DDS set is inconsistent; the texture may load with wrong or missing \
                 mips in game (the base game or another pak may supply missing parts)"
            }
            Self::MultipleDataPaks => {
                "more than one Data/*.pak: the game loads them all, but Steam Workshop \
                 allows a single Data pak per mod — select only this mod on the Merge \
                 page and use Pak merge to consolidate into Data/<modid>.pak"
            }
            Self::PatchTableSuffixMismatch => {
                "patch table suffix is not the manifest modid: the game only applies \
                 <table>__<modid>.xml patches (and their .tbl shadows), so this \
                 table never applies — rename the suffix to the modid (merge and \
                 export do this automatically)"
            }
            Self::StormSuffixMismatch => {
                "storm patch suffix is not the manifest modid: the game only loads \
                 storm__<modid>.xml, so this storm never runs — rename the suffix \
                 to the modid (export does this automatically)"
            }
            Self::LocalizationPatchMismatch => {
                "localisation patch will not load: the game only loads \
                 text*__<modid>.xml patches (vanilla-named text_*.xml overrides are \
                 the other mechanism) — rename it to text__<modid>.xml shape"
            }
            Self::ShadowedPakEntry => {
                "same inner path in several Data paks: the game opens paks in \
                 lexicographic order and only the last copy applies, earlier \
                 copies are silently shadowed"
            }
            Self::InvalidCfgComment => {
                "invalid cfg comment marker(s): the game logs an error and ignores \
                 those lines; ModForge rewrites them as ';' on save"
            }
            Self::SoundPackProblem => {
                "Sound Framework pack problem (detail names the section/key); \
                 the framework logs the same class of problem in KCD2_SoundFramework.log"
            }
            Self::AnimationPatchProblem => {
                "Animation Framework patch problem (detail names the element); \
                 the framework logs what it merged in KCD2_AnimationFramework.log"
            }
            Self::IncompletePakSplit => {
                "split pak set incomplete/inconsistent; re-export with pak splitting \
                 or ship the unsplit pak alone — a missing part silently loses its entries"
            }
            Self::NativeBinary => {
                "native .asi/DLL binary in a data mod: nothing loads it from a pak or mod folder \
                 (ASI plugins belong beside the loader in Bin/<build>/, KCSE DLLs under \
                 KCSE/Plugins/); native mods hook game internals, so expect breakage after \
                 game patches and suspect them first on crashes"
            }
            Self::InvalidMovieHeader => {
                "movie header is invalid; the game may not play this .gfx/.bk2 \
                 (header metadata only was read, nothing decoded)"
            }
            Self::InvalidChunkTable => {
                "CrCh chunk table is invalid; the game may not load this model/animation \
                 (chunk table only was read, no geometry decoded)"
            }
            Self::InvalidImageHeader => {
                "JPEG DQT (quantization table) segment is invalid; strict decoders refuse \
                 this file (the base game ships one like it; ModForge preview repairs the \
                 header in memory, the file itself is unchanged)"
            }
            Self::SchemaViolation => {
                "table XML violates the shipped .xsd schema; the game database loader may reject the row or table"
            }
            Self::SchemaUnknownAttribute => {
                "attribute is not declared in the shipped .xsd schema (schemas can lag the game; check the spelling)"
            }
            Self::LooseOverridesPak => {
                "zzz_ loose-overrides pak: that it loads last is a lexicographic pak-order inference, unproven in game (within a mod, against other mods/mod_order.txt, patch tables applying) — detail names the interactions in this mod"
            }
        }
    }
}

/// A KCD2Tools framework a mod can be authored against.
/// Detection is by shipped file shape only (the formats are
/// documented upstream and still moving; ROADMAP tracks
/// them) — ModForge links out, it does not implement either
/// runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, const_enum::VariantName)]
pub enum Framework {
    #[name = "sound-framework"]
    Sound,
    #[name = "animation-framework"]
    Animation,
}

impl Framework {
    #[must_use]
    pub const fn label(self) -> &'static str {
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
            self.framework.label(),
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
    let file = rel.rsplit(['/', '\\']).next().unwrap_or(rel);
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
    /// `(errors, warnings, infos)` in one pass — the text,
    /// JSON and GUI summaries all want the triple.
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
        self.findings
            .iter()
            .any(|f| f.severity() == Severity::Error)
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
                f.severity().name(),
                f.kind.name(),
                f.location(),
                f.message()
            );
        }
        for dep in &self.frameworks {
            let _ = writeln!(
                out,
                "dependency [{}] {} — authored against it ({}); install it separately: {} · {}",
                dep.framework.name(),
                dep.framework.label(),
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
                    "severity": f.severity().name(),
                    "kind": f.kind.name(),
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
                "kind": dep.framework.name(),
                "name": dep.framework.label(),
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
    seen: BTreeSet<(FindingKind, String, String, String)>,
}

impl Collector {
    fn push(&mut self, kind: FindingKind, path: String, origin: Origin, detail: String) {
        // A pak may carry the same entry twice (or in two
        // casings); one finding per class + location.
        // Detail is part of the identity: one authored
        // file can carry several distinct named problems,
        // while an exact duplicate (same entry twice in a
        // pak) still collapses to one finding.
        let key = (
            kind,
            origin.as_str().to_ascii_lowercase(),
            path.to_ascii_lowercase(),
            detail.clone(),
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
    fn finish(self, collector: &mut Collector, report: &mut ValidationReport) -> BTreeSet<String> {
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
        defined_union.into_iter().map(str::to_owned).collect()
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

/// Empty-identity template rows: a registered row whose
/// identity id (or a composite part) is empty — the
/// official-tool `<perk perk_id=""/>` placeholder every
/// perk mod ships — plus the legacy anyperk shape (empty
/// literal `id` attribute anywhere below the root).
fn dummy_empty_id_rows(root: &XmlNode) -> usize {
    fn legacy(node: &XmlNode) -> usize {
        let own = usize::from(
            node.attrs
                .iter()
                .any(|(n, v)| n.eq_ignore_ascii_case("id") && v.trim().is_empty()),
        );
        own + node.children.iter().map(legacy).sum::<usize>()
    }
    let registered: usize = root
        .children
        .iter()
        .flat_map(|group| &group.children)
        .filter(|row| {
            crate::model::ItemEntry::by_xml_obj_name(&row.tag)
                .is_some_and(|entry| crate::model::empty_identity_id(&entry.id_of(row)))
        })
        .count();
    // A row matching both shapes counts once: legacy
    // `id=""` rows are rarely registered rows too, and
    // the finding is aggregated per file either way.
    registered.max(root.children.iter().map(legacy).sum())
}

/// Row tags belonging to another table class: a registered
/// row (`<perk>`) sitting in a group that is some other
/// class's parent (`<buffs>`), or in a file whose stem is
/// some other class's table (`buff__<mod>.xml`). Legitimately
/// mixed tables pass: every item class shares `ItemClasses`
/// / `item`, cutscenes and tutorials likewise, and unknown
/// (generic) row tags are not judged. Aggregated per
/// (group, tag) so a hand-merged pak reports once per kind.
fn foreign_table_rows(path: &str, root: &XmlNode) -> Vec<String> {
    let stem = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(".xml")
        .trim_end_matches(".XML")
        .split("__")
        .next()
        .unwrap_or_default();
    let stem_known = crate::model::ItemEntry::all()
        .iter()
        .any(|e| e.file_name.eq_ignore_ascii_case(stem));
    let mut counts: BTreeMap<(String, &'static str, &'static str), usize> = BTreeMap::new();
    for group in &root.children {
        let group_known = crate::model::ItemEntry::all()
            .iter()
            .any(|e| e.parent_name == group.tag);
        for row in &group.children {
            let Some(entry) = crate::model::ItemEntry::by_xml_obj_name(&row.tag) else {
                continue;
            };
            let wrong_group = group_known && entry.parent_name != group.tag;
            let wrong_file = stem_known && !entry.file_name.eq_ignore_ascii_case(stem);
            if wrong_group || wrong_file {
                *counts
                    .entry((group.tag.clone(), entry.xml_obj_name, entry.file_name))
                    .or_default() += 1;
            }
        }
    }
    counts
        .into_iter()
        .map(|((group, tag, file), n)| {
            format!("{n} <{tag}> row(s) in <{group}> (belongs in {file} table)")
        })
        .collect()
}

fn check_table_xml(
    collector: &mut Collector,
    report: &mut ValidationReport,
    lang: &mut LangKeys,
    scan: &mut ScanState,
    (path, origin, source): (String, Origin, &Path),
    bytes: &[u8],
) {
    report.table_xml_checked += 1;
    scan.xml_locations
        .push((path.clone(), origin.clone(), source.to_path_buf()));
    match crate::xml::parse(bytes) {
        None => collector.push(FindingKind::MalformedTableXml, path, origin, String::new()),
        Some(root) => {
            for detail in foreign_table_rows(&path, &root) {
                collector.push(
                    FindingKind::ForeignTableRow,
                    path.clone(),
                    origin.clone(),
                    detail,
                );
            }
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
fn check_localization_file(
    collector: &mut Collector,
    lang: &mut LangKeys,
    scan: &mut ScanState,
    file: &Path,
    rel: &str,
    mod_id: Option<&str>,
) {
    let mut parts = rel.split('/');
    let (Some(top), Some(second)) = (parts.next(), parts.next()) else {
        return;
    };
    if !top.eq_ignore_ascii_case("localization") {
        return;
    }
    let rest: Vec<&str> = parts.collect();
    // Voice pak (`<Language>.pak`): index recordings for
    // Sound pack Voice= resolution; not text localisation.
    if rest.is_empty()
        && ends_with_ignore_case(second, ".pak")
        && !ends_with_ignore_case(second, "_xml.pak")
    {
        if let Ok(entries) = crate::pak::entry_index(file) {
            let lang_name = second
                .rsplit_once('.')
                .map_or(second, |(stem, _)| stem)
                .to_ascii_lowercase();
            for (name, _) in entries {
                let lower = name.replace('\\', "/").to_ascii_lowercase();
                scan.voice_recordings.insert(lower.clone());
                scan.voice_recordings.insert(format!("{lang_name}/{lower}"));
                scan.shipped.insert(format!("localization/{lower}"));
            }
        }
        return;
    }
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
                    if let Some(mod_id) = mod_id
                        && localization_patch_mismatch(&entry.name, mod_id)
                    {
                        collector.push(
                            FindingKind::LocalizationPatchMismatch,
                            entry.name.clone(),
                            Origin::Pak(rel.to_owned()),
                            format!("modid is {mod_id}"),
                        );
                    }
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
    if loose_table
        && let Some(mod_id) = mod_id
        && localization_patch_mismatch(rel, mod_id)
    {
        collector.push(
            FindingKind::LocalizationPatchMismatch,
            rel.to_owned(),
            Origin::Loose,
            format!("modid is {mod_id}"),
        );
    }
    if loose_table && let Ok(bytes) = std::fs::read(file) {
        let keys: Vec<String> = crate::localization::parse_table(&bytes)
            .into_keys()
            .collect();
        if !keys.is_empty() {
            LangKeys::add(&mut lang.defined, rel, &Origin::Loose, keys);
        }
    }
}

/// Cross-file scan accumulators: framework evidence and
/// Data-pak inner paths (lowercased -> first-seen casing +
/// paks carrying it, for the shadowed-entry finding).
#[derive(Default)]
struct ScanState {
    frameworks: BTreeMap<Framework, BTreeSet<String>>,
    /// Framework-authored files with content, for the
    /// authoring checks (Sound packs, Animation patches).
    authored: Vec<crate::framework_authoring::AuthoredFile>,
    /// Every shipped path, lowercased (loose rel + pak
    /// inner + localisation pak entries).
    shipped: BTreeSet<String>,
    /// Voice recordings, lowercased `<lang>/...ogg` or
    /// bare inner path from a language voice pak.
    voice_recordings: BTreeSet<String>,
    pak_inner_paths: BTreeMap<String, (String, BTreeSet<String>)>,
    /// Shipped `Scripts/Mods/*.lua` inner paths (loose +
    /// pak), for the missing-entry-point finding.
    lua_scripts: BTreeSet<String>,
    /// Shipped `.xsd` schemas (inner path, origin, bytes)
    /// for the schema-validation pass.
    schemas: Vec<(String, Origin, Vec<u8>)>,
    /// Table XML locations (path, origin, source file:
    /// the loose file or the pak carrying it), re-read
    /// only when the mod ships a schema to check against.
    xml_locations: Vec<(String, Origin, PathBuf)>,
}

impl ScanState {
    fn observe_lua(&mut self, inner: &str) {
        let inner = inner.replace('\\', "/");
        if inner
            .get(.."Scripts/Mods/".len())
            .is_some_and(|p| p.eq_ignore_ascii_case("Scripts/Mods/"))
            && ends_with_ignore_case(&inner, ".lua")
        {
            self.lua_scripts.insert(inner);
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
    let mut data_pak_names: Vec<String> = Vec::new();
    let mut scan = ScanState::default();
    let mut dds = dds_sets::DdsSets::default();
    let mut files = Vec::new();
    crate::pak::collect_files(mod_dir, &mut files);
    files.sort();
    for file in &files {
        let Ok(rel) = file.strip_prefix(mod_dir) else {
            continue;
        };
        let rel = crate::util::slash_path(rel);
        if is_stage_rel(&rel) {
            continue;
        }
        if let Some(framework) = detect_framework_path(&rel) {
            scan.frameworks
                .entry(framework)
                .or_default()
                .insert(rel.clone());
        }
        scan.shipped.insert(rel.to_ascii_lowercase());
        if let Some(inner) = strip_data_prefix(&rel) {
            scan.shipped.insert(inner.to_ascii_lowercase());
        }
        if rel.to_ascii_lowercase().starts_with("localization/")
            && ends_with_ignore_case(&rel, ".ogg")
        {
            scan.voice_recordings
                .insert(rel["localization/".len()..].to_ascii_lowercase());
        }
        if crate::framework_authoring::is_authored_path(&rel)
            && let Ok(bytes) = std::fs::read(file)
            && bytes.len() <= 4 * 1024 * 1024
        {
            scan.authored
                .push(crate::framework_authoring::AuthoredFile {
                    path: rel.clone(),
                    origin: "loose".to_owned(),
                    bytes,
                });
        }
        if let Some(kind) = crate::native_mod::classify_native_path(&rel)
            && kind != crate::native_mod::NativeKind::KcsePlugin
        {
            collector.push(
                FindingKind::NativeBinary,
                rel.clone(),
                Origin::Loose,
                format!("{} ({})", kind.label(), kind.name()),
            );
        }
        let Some(inner) = strip_data_prefix(&rel) else {
            // Not table data; may still define localisation keys.
            check_localization_file(
                &mut collector,
                &mut lang,
                &mut scan,
                file,
                &rel,
                report.mod_id.as_deref(),
            );
            // A shipped root .cfg (mod.cfg & friends) with
            // `//`/`#` comments: the game rejects those
            // lines. One finding per file, kinds aggregated.
            if !rel.contains('/')
                && ends_with_ignore_case(&rel, ".cfg")
                && let Ok(bytes) = std::fs::read(file)
            {
                let warnings =
                    crate::cfg::invalid_comment_warnings(&String::from_utf8_lossy(&bytes));
                if !warnings.is_empty() {
                    collector.push(
                        FindingKind::InvalidCfgComment,
                        rel.clone(),
                        Origin::Loose,
                        warnings.join("; "),
                    );
                }
            }
            continue;
        };
        if ends_with_ignore_case(&rel, ".pak") {
            // Only Data/*.pak mounts; a nested pak is inert.
            if inner.contains('/') {
                continue;
            }
            report.paks += 1;
            data_pak_names.push(rel.clone());
            check_pak(
                &mut collector,
                &mut report,
                &mut lang,
                &mut dds,
                &mut scan,
                file,
                &rel,
            );
            continue;
        }
        report.loose_files += 1;
        scan.observe_lua(inner);
        // Unknown size is not zero size: a metadata failure
        // (file vanished mid-scan) must not classify as an
        // empty .tbl / truncated .dds.
        let size = std::fs::metadata(file).ok().map(|m| m.len());
        if let Some(kind) = size.and_then(|size| {
            classify_table_entry(inner, size).or_else(|| classify_texture_entry(inner, size))
        }) {
            collector.push(kind, rel.clone(), Origin::Loose, String::new());
        }
        if in_tables(inner)
            && ends_with_ignore_case(inner, ".tbl")
            && size.is_some_and(|size| size > 0 && size <= MAX_TBL_CHECK_BYTES)
            && let Ok(bytes) = std::fs::read(file)
        {
            check_tbl_bytes(&mut collector, &bytes, rel.clone(), Origin::Loose);
        }
        check_patch_table_suffix(
            &mut collector,
            inner,
            rel.clone(),
            Origin::Loose,
            report.mod_id.as_deref(),
        );
        if let Some(size) = size {
            dds.observe(inner, size, &Origin::Loose, &rel);
        }
        if is_main_dds(inner) && size.is_none_or(|size| size >= DDS_HEADER_BYTES) {
            check_dds_header(
                &mut collector,
                &mut dds,
                file,
                inner,
                size.unwrap_or(u64::MAX),
                rel.clone(),
                Origin::Loose,
            );
        }
        if dds_sets::is_alpha_dds(inner) {
            read_dds_prefix(
                &mut dds,
                file,
                inner,
                size.unwrap_or(u64::MAX),
                &rel,
                &Origin::Loose,
            );
        }
        if crate::movie::is_movie_file(inner) {
            check_movie_header(
                &mut collector,
                file,
                inner,
                size,
                rel.clone(),
                Origin::Loose,
            );
        }
        if crate::crch::is_crch_file(inner) {
            check_crch_table(
                &mut collector,
                file,
                inner,
                size,
                rel.clone(),
                Origin::Loose,
            );
        }
        if is_jpeg_file(inner) {
            check_jpeg_header(&mut collector, file, rel.clone(), Origin::Loose);
        }
        if ends_with_ignore_case(inner, ".xsd")
            && let Ok(bytes) = std::fs::read(file)
            && bytes.len() <= 4 * 1024 * 1024
        {
            scan.schemas.push((rel.clone(), Origin::Loose, bytes));
        }
        if is_table_xml(inner) {
            match std::fs::read(file) {
                Ok(bytes) => check_table_xml(
                    &mut collector,
                    &mut report,
                    &mut lang,
                    &mut scan,
                    (rel.clone(), Origin::Loose, file),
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

    check_pak_split_sets(&mut collector, &data_pak_names);
    check_loose_overrides_paks(&mut collector, &data_pak_names, &scan);
    if data_pak_names.len() > 1 {
        collector.push(
            FindingKind::MultipleDataPaks,
            "Data".to_owned(),
            Origin::Loose,
            format!(
                "{} Data paks: {}",
                data_pak_names.len(),
                data_pak_names.join(", ")
            ),
        );
    }
    // Shadowed inner paths: same entry in several Data
    // paks, lexicographically last pak wins (game log
    // order). Localisation language paks are not Data
    // paks, so their repeated text__<modid>.xml is exempt
    // by construction.
    for (inner, paks) in scan.pak_inner_paths.values() {
        if paks.len() > 1 {
            let mut ordered: Vec<&String> = paks.iter().collect();
            ordered.sort_by(|a, b| crate::util::cmp_ignore_ascii_case(a, b));
            let winner = (*ordered.last().expect("more than one pak")).clone();
            let sample = ordered
                .iter()
                .take(4)
                .map(|pak| pak.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let more = if ordered.len() > 4 {
                format!(" (+{} more)", ordered.len() - 4)
            } else {
                String::new()
            };
            collector.push(
                FindingKind::ShadowedPakEntry,
                inner.clone(),
                Origin::Pak(winner.clone()),
                format!(
                    "in {} Data paks ({sample}{more}); {winner} wins",
                    ordered.len()
                ),
            );
        }
    }
    if let Some(mod_id) = &report.mod_id
        && !scan.lua_scripts.is_empty()
        && !scan
            .lua_scripts
            .iter()
            .any(|inner| inner.eq_ignore_ascii_case(&format!("Scripts/Mods/{mod_id}.lua")))
    {
        let shown: Vec<&String> = scan.lua_scripts.iter().take(4).collect();
        collector.push(
            FindingKind::MissingLuaEntryPoint,
            format!("Scripts/Mods/{mod_id}.lua"),
            Origin::Loose,
            format!(
                "ships {} but no entry point for modid {mod_id}",
                shown
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    check_schemas(&mut collector, &scan);
    report.frameworks = scan
        .frameworks
        .into_iter()
        .map(|(framework, evidence)| FrameworkDependency {
            framework,
            evidence: evidence.into_iter().collect(),
        })
        .collect();
    dds.finish(&mut collector);
    let defined_keys = lang.finish(&mut collector, &mut report);
    if !scan.authored.is_empty() {
        let ctx = crate::framework_authoring::AuthoringContext {
            shipped: scan.shipped.clone(),
            defined_keys,
            voice_recordings: scan.voice_recordings.clone(),
            mod_id: report.mod_id.clone(),
        };
        for authored_problem in crate::framework_authoring::check_authored(&scan.authored, &ctx) {
            let origin = if authored_problem.origin == "loose" {
                Origin::Loose
            } else {
                Origin::Pak(authored_problem.origin.clone())
            };
            collector.push(
                if authored_problem.animation {
                    FindingKind::AnimationPatchProblem
                } else {
                    FindingKind::SoundPackProblem
                },
                authored_problem.path,
                origin,
                authored_problem.detail,
            );
        }
    }
    report.findings = collector.findings;
    // Cached key: the comparator form allocated two
    // location strings + lowercase copies per comparison.
    report
        .findings
        .sort_by_cached_key(|f| (f.severity(), f.location().to_ascii_lowercase(), f.kind));
    Ok(report)
}

/// `Data/<inner>` (any casing) -> `<inner>`; `None` outside `Data/`.
/// Shared with PTF conversion's loose-file scan.
pub(crate) fn strip_data_prefix(rel: &str) -> Option<&str> {
    rel.get(..5)
        .filter(|p| p.eq_ignore_ascii_case("data/"))
        .map(|_| &rel[5..])
}

/// Header-check one loose `.gfx` / `.bk2`: first
/// [`crate::movie::MOVIE_HEADER_BYTES`] only, never the
/// whole movie. An unreadable header is the same warning
/// class (the movie cannot be vetted), with the read
/// error as detail.
/// Largest `.tbl` validation decompresses/reads whole
/// for the structural check (vanilla tables top out near
/// 3 MiB; past this the name+size `BinaryTbl` warning
/// stands alone rather than slurping a stray huge file).
const MAX_TBL_CHECK_BYTES: u64 = 64 * 1024 * 1024;

/// Structural check of one non-empty `.tbl`'s bytes.
/// Sound tables and unknown format versions add nothing
/// (the `BinaryTbl` warning already fired from name+size;
/// unknown is not proven broken).
fn check_tbl_bytes(collector: &mut Collector, bytes: &[u8], path: String, origin: Origin) {
    match crate::tbl::inspect_tbl(bytes) {
        Ok(_) | Err(crate::tbl::TblError::UnsupportedVersion(_)) => {}
        Err(e) => collector.push(FindingKind::InvalidBinaryTbl, path, origin, e.to_string()),
    }
}

fn check_movie_header(
    collector: &mut Collector,
    file: &Path,
    inner: &str,
    size: Option<u64>,
    path: String,
    origin: Origin,
) {
    use std::io::Read as _;
    let mut bytes = Vec::with_capacity(crate::movie::MOVIE_HEADER_BYTES as usize);
    let read = std::fs::File::open(file).and_then(|f| {
        f.take(crate::movie::MOVIE_HEADER_BYTES)
            .read_to_end(&mut bytes)
    });
    match read {
        Ok(_) => {
            // A short read is the whole file (EOF); a full
            // prefix needs the metadata size for the
            // declared-length check.
            let total = if (bytes.len() as u64) < crate::movie::MOVIE_HEADER_BYTES {
                bytes.len() as u64
            } else {
                size.unwrap_or(bytes.len() as u64)
            };
            check_movie_header_bytes(collector, inner, &bytes, total, path, origin);
        }
        Err(e) => collector.push(
            FindingKind::InvalidMovieHeader,
            path,
            origin,
            format!("header unreadable: {e}"),
        ),
    }
}

/// Shared loose/pak movie verdict: named problems joined
/// into one finding per file.
fn check_movie_header_bytes(
    collector: &mut Collector,
    inner: &str,
    bytes: &[u8],
    total_size: u64,
    path: String,
    origin: Origin,
) {
    if let Some(meta) = crate::movie::movie_metadata(inner, bytes, total_size)
        && !meta.problems.is_empty()
    {
        collector.push(
            FindingKind::InvalidMovieHeader,
            path,
            origin,
            meta.problems.join("; "),
        );
    }
}

/// Chunk-table check one loose `CrCh` file: table-sized
/// prefix only, never the whole geometry.
fn check_crch_table(
    collector: &mut Collector,
    file: &Path,
    inner: &str,
    size: Option<u64>,
    path: String,
    origin: Origin,
) {
    use std::io::Read as _;
    let mut bytes = Vec::with_capacity(crate::crch::CRCH_TABLE_BYTES as usize);
    let read = std::fs::File::open(file).and_then(|f| {
        f.take(crate::crch::CRCH_TABLE_BYTES)
            .read_to_end(&mut bytes)
    });
    match read {
        Ok(_) => {
            let total = if (bytes.len() as u64) < crate::crch::CRCH_TABLE_BYTES {
                bytes.len() as u64
            } else {
                size.unwrap_or(bytes.len() as u64)
            };
            check_crch_table_bytes(collector, inner, &bytes, total, path, origin);
        }
        Err(e) => collector.push(
            FindingKind::InvalidChunkTable,
            path,
            origin,
            format!("chunk table unreadable: {e}"),
        ),
    }
}

/// Shared loose/pak CrCh verdict: named problems joined
/// into one finding per file.
fn check_crch_table_bytes(
    collector: &mut Collector,
    inner: &str,
    bytes: &[u8],
    total_size: u64,
    path: String,
    origin: Origin,
) {
    if let Some(meta) = crate::crch::crch_metadata(inner, bytes, total_size)
        && !meta.problems.is_empty()
    {
        collector.push(
            FindingKind::InvalidChunkTable,
            path,
            origin,
            meta.problems.join("; "),
        );
    }
}

/// JPEG names the DQT check applies to.
fn is_jpeg_file(inner: &str) -> bool {
    ends_with_ignore_case(inner, ".jpg") || ends_with_ignore_case(inner, ".jpeg")
}

/// Header prefix the JPEG DQT check reads: DQT/SOF live
/// in the header segments, before SOS; 256 KiB covers
/// large APP segments without slurping the image.
const JPEG_HEADER_BYTES: u64 = 256 * 1024;

/// DQT-check one loose JPEG from a header prefix.
fn check_jpeg_header(collector: &mut Collector, file: &Path, path: String, origin: Origin) {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    let read =
        std::fs::File::open(file).and_then(|f| f.take(JPEG_HEADER_BYTES).read_to_end(&mut bytes));
    match read {
        Ok(_) => check_jpeg_header_bytes(collector, &bytes, path, origin),
        Err(e) => collector.push(
            FindingKind::InvalidImageHeader,
            path,
            origin,
            format!("header unreadable: {e}"),
        ),
    }
}

/// Shared loose/pak JPEG DQT verdict (warning only).
fn check_jpeg_header_bytes(collector: &mut Collector, bytes: &[u8], path: String, origin: Origin) {
    if let Some(problem) = crate::tex::codec::jpeg_dqt_problem(bytes) {
        collector.push(FindingKind::InvalidImageHeader, path, origin, problem);
    }
}

/// Header-check one loose main `.dds`: first 148 bytes only,
/// never the whole texture. An unreadable header is the same
/// warning class (the texture cannot be vetted), with the
/// read error as detail.
fn check_dds_header(
    collector: &mut Collector,
    dds: &mut dds_sets::DdsSets,
    file: &Path,
    inner: &str,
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
                collector.push(
                    FindingKind::InvalidDdsHeader,
                    path.clone(),
                    origin.clone(),
                    problems,
                );
            }
            dds.observe_header(inner, &bytes, total, &origin, &path);
        }
        Err(e) => collector.push(
            FindingKind::InvalidDdsHeader,
            path,
            origin,
            format!("header unreadable: {e}"),
        ),
    }
}

/// Read an alpha companion's header prefix (magic trimmed,
/// 144 bytes max) into the set checker. No finding here:
/// a broken companion is the set finding's detail.
fn read_dds_prefix(
    dds: &mut dds_sets::DdsSets,
    file: &Path,
    inner: &str,
    size: u64,
    path: &str,
    origin: &Origin,
) {
    use std::io::Read as _;
    let mut bytes = Vec::with_capacity(dds_sets::ALPHA_PREFIX_BYTES as usize);
    if std::fs::File::open(file)
        .and_then(|f| f.take(dds_sets::ALPHA_PREFIX_BYTES).read_to_end(&mut bytes))
        .is_ok()
    {
        let total = if (bytes.len() as u64) < dds_sets::ALPHA_PREFIX_BYTES {
            bytes.len() as u64
        } else {
            size.max(dds_sets::ALPHA_PREFIX_BYTES)
        };
        dds.observe_header(inner, &bytes, total, origin, path);
    }
}

/// Patch table whose `__<suffix>` is not the modid: the
/// game applies only `<table>__<modid>` (2026-12-24 log),
/// so the table is dead weight. The `.tbl` shadow beside
/// it is the same mistake under the same suffix, but a
/// shadow carried alone (merged mods kept
/// `perk__<source>.tbl` while the XML regenerated as
/// `perk__<merged>.xml`) is exactly the inert file this
/// must catch, so `.tbl` warns too.
fn check_patch_table_suffix(
    collector: &mut Collector,
    inner: &str,
    path: String,
    origin: Origin,
    mod_id: Option<&str>,
) {
    if (is_table_xml(inner) || (in_tables(inner) && ends_with_ignore_case(inner, ".tbl")))
        && let (Some(suffix), Some(mod_id)) = (patch_suffix(inner), mod_id)
        && !suffix.eq_ignore_ascii_case(mod_id)
    {
        collector.push(
            FindingKind::PatchTableSuffixMismatch,
            path.clone(),
            origin.clone(),
            format!("suffix is {suffix}, modid is {mod_id}"),
        );
    }
    // STORM patch under Libs/Storm: same __<modid> rule.
    let in_storm = inner
        .get(.."libs/storm/".len())
        .is_some_and(|p| p.eq_ignore_ascii_case("libs/storm/"));
    let file = inner.rsplit('/').next().unwrap_or(inner);
    if in_storm
        && let (Some(suffix), Some(mod_id)) = (crate::services::storm_patch_suffix(file), mod_id)
        && !suffix.eq_ignore_ascii_case(mod_id)
    {
        collector.push(
            FindingKind::StormSuffixMismatch,
            path,
            origin,
            format!("suffix is {suffix}, modid is {mod_id}"),
        );
    }
}

/// Schema pass: validate shipped table XML against the
/// `.xsd` schemas the mod itself ships. A document is
/// checked against the schema it declares
/// (`xsi:noNamespaceSchemaLocation`) or, failing that, a
/// shipped schema whose stem matches the table stem
/// (`item.xsd` ↔ `item.xml` / `item__<mod>.xml`). No
/// shipped schema = no pass: validate has no game dir,
/// and inventing a schema would flag valid rows. The
/// game-dir schemas are `--xsd-list`/`--xsd-check`.
fn check_schemas(collector: &mut Collector, scan: &ScanState) {
    if scan.schemas.is_empty() {
        return;
    }
    let mut parsed: Vec<(String, crate::xsd::XsdSchema)> = Vec::new();
    for (path, origin, bytes) in &scan.schemas {
        match crate::xsd::parse_xsd(bytes, path) {
            Ok(schema) if !schema.elements.is_empty() => {
                let base = path.rsplit('/').next().unwrap_or(path).to_owned();
                parsed.push((base, schema));
            }
            Ok(_) => collector.push(
                FindingKind::SchemaViolation,
                path.clone(),
                origin.clone(),
                "schema declares no elements; nothing can be validated against it".to_owned(),
            ),
            Err(e) => collector.push(
                FindingKind::SchemaViolation,
                path.clone(),
                origin.clone(),
                e.to_string(),
            ),
        }
    }
    if parsed.is_empty() {
        return;
    }
    for (path, origin, source) in &scan.xml_locations {
        let bytes = match origin {
            Origin::Loose => std::fs::read(source).ok(),
            Origin::Pak(_) => crate::pak::read_entries_filtered(source, |name| {
                name.replace('\\', "/").eq_ignore_ascii_case(path)
            })
            .ok()
            .and_then(|entries| entries.into_iter().next().map(|e| e.data)),
        };
        let Some(bytes) = bytes else { continue };
        let Some(root) = crate::xml::parse(&bytes) else {
            continue; // malformed already reported
        };
        let declared = crate::xsd::declared_schema_name(&root);
        let stem = path
            .rsplit('/')
            .next()
            .unwrap_or(path)
            .trim_end_matches(".xml")
            .trim_end_matches(".XML");
        let table_stem = stem.split("__").next().unwrap_or(stem);
        let Some((schema_name, schema)) = parsed.iter().find(|(base, _)| {
            declared
                .as_deref()
                .is_some_and(|d| d.eq_ignore_ascii_case(base))
                || base
                    .trim_end_matches(".xsd")
                    .trim_end_matches(".XSD")
                    .eq_ignore_ascii_case(table_stem)
        }) else {
            continue;
        };
        let issues = crate::xsd::validate_xml(schema, &root);
        for issue in issues.iter().take(50) {
            collector.push(
                if issue.kind == crate::xsd::XsdIssueKind::UnknownAttr {
                    FindingKind::SchemaUnknownAttribute
                } else {
                    FindingKind::SchemaViolation
                },
                path.clone(),
                origin.clone(),
                format!("{schema_name}: {issue}"),
            );
        }
        if issues.len() > 50 {
            collector.push(
                FindingKind::SchemaViolation,
                path.clone(),
                origin.clone(),
                format!(
                    "{schema_name}: and {} more schema issue(s) in this file",
                    issues.len() - 50
                ),
            );
        }
    }
}

fn check_pak(
    collector: &mut Collector,
    report: &mut ValidationReport,
    lang: &mut LangKeys,
    dds: &mut dds_sets::DdsSets,
    scan: &mut ScanState,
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
            scan.frameworks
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
        check_patch_table_suffix(
            collector,
            inner,
            inner.clone(),
            Origin::Pak(pak_rel.to_owned()),
            report.mod_id.as_deref(),
        );
        if let Some(kind) = crate::native_mod::classify_native_path(inner) {
            collector.push(
                FindingKind::NativeBinary,
                inner.clone(),
                Origin::Pak(pak_rel.to_owned()),
                format!(
                    "{} ({}) inside a pak; native code never loads from a pak",
                    kind.label(),
                    kind.name()
                ),
            );
        }
        scan.observe_lua(inner);
        scan.shipped
            .insert(inner.replace('\\', "/").to_ascii_lowercase());
        scan.pak_inner_paths
            .entry(inner.replace('\\', "/").to_lowercase())
            .or_insert_with(|| (inner.clone(), BTreeSet::new()))
            .1
            .insert(pak_rel.to_owned());
        dds.observe(inner, *size, &Origin::Pak(pak_rel.to_owned()), inner);
    }
    // Decompress table XML and non-empty .tbl whole
    // (capped), main-.dds headers as a
    // 148-byte prefix and movie headers as a 4 KiB prefix,
    // in one pak pass; everything else stayed
    // central-directory data. A truncated .dds (<128 B) was
    // already flagged from the index and its prefix is the
    // whole entry, which dds_header_problems stays silent on.
    // Movie declared-length checks need the entry's real
    // size from the index, not the prefix length.
    let movie_sizes: std::collections::HashMap<&str, u64> = entries
        .iter()
        .filter(|(inner, _)| crate::movie::is_movie_file(inner))
        .map(|(inner, size)| (inner.as_str(), *size))
        .collect();
    let crch_sizes: std::collections::HashMap<&str, u64> = entries
        .iter()
        .filter(|(inner, _)| crate::crch::is_crch_file(inner))
        .map(|(inner, size)| (inner.as_str(), *size))
        .collect();
    let tbl_sizes: std::collections::HashMap<&str, u64> = entries
        .iter()
        .filter(|(inner, size)| {
            in_tables(inner)
                && ends_with_ignore_case(inner, ".tbl")
                && *size > 0
                && *size <= MAX_TBL_CHECK_BYTES
        })
        .map(|(inner, size)| (inner.as_str(), *size))
        .collect();
    let keep = |name: &str| {
        !is_stage_inner(name)
            && (tbl_sizes.contains_key(name)
                || is_table_xml(name)
                || ends_with_ignore_case(name, ".xsd")
                || is_main_dds(name)
                || dds_sets::is_alpha_dds(name)
                || crate::movie::is_movie_file(name)
                || crate::crch::is_crch_file(name)
                || is_jpeg_file(name)
                || crate::framework_authoring::is_authored_path(name))
    };
    let limit = |name: &str| {
        if is_main_dds(name) {
            Some(DDS_DX10_HEADER_BYTES)
        } else if dds_sets::is_alpha_dds(name) {
            Some(dds_sets::ALPHA_PREFIX_BYTES)
        } else if crate::movie::is_movie_file(name) {
            Some(crate::movie::MOVIE_HEADER_BYTES)
        } else if crate::crch::is_crch_file(name) {
            Some(crate::crch::CRCH_TABLE_BYTES)
        } else if is_jpeg_file(name) {
            Some(JPEG_HEADER_BYTES)
        } else {
            None
        }
    };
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
                if ends_with_ignore_case(&entry.name, ".xsd") && entry.data.len() <= 4 * 1024 * 1024
                {
                    scan.schemas.push((
                        entry.name.clone(),
                        Origin::Pak(pak_rel.to_owned()),
                        entry.data.clone(),
                    ));
                }
                if crate::framework_authoring::is_authored_path(&entry.name)
                    && entry.data.len() <= 4 * 1024 * 1024
                {
                    scan.authored
                        .push(crate::framework_authoring::AuthoredFile {
                            path: entry.name.clone(),
                            origin: pak_rel.to_owned(),
                            bytes: entry.data.clone(),
                        });
                }
                if crate::crch::is_crch_file(&entry.name) {
                    let total = crch_sizes
                        .get(entry.name.as_str())
                        .copied()
                        .unwrap_or(entry.data.len() as u64);
                    check_crch_table_bytes(
                        collector,
                        &entry.name.clone(),
                        &entry.data,
                        total,
                        entry.name.clone(),
                        Origin::Pak(pak_rel.to_owned()),
                    );
                } else if is_jpeg_file(&entry.name) {
                    check_jpeg_header_bytes(
                        collector,
                        &entry.data,
                        entry.name.clone(),
                        Origin::Pak(pak_rel.to_owned()),
                    );
                } else if crate::movie::is_movie_file(&entry.name) {
                    let total = movie_sizes
                        .get(entry.name.as_str())
                        .copied()
                        .unwrap_or(entry.data.len() as u64);
                    check_movie_header_bytes(
                        collector,
                        &entry.name.clone(),
                        &entry.data,
                        total,
                        entry.name.clone(),
                        Origin::Pak(pak_rel.to_owned()),
                    );
                } else if dds_sets::is_alpha_dds(&entry.name) {
                    dds.observe_header(
                        &entry.name.clone(),
                        &entry.data,
                        entry.data.len() as u64,
                        &Origin::Pak(pak_rel.to_owned()),
                        &entry.name.clone(),
                    );
                } else if is_main_dds(&entry.name) {
                    // Prefix length stands in for total size:
                    // under 148 it is the whole entry, at 148
                    // the entry is at least that long — exactly
                    // what the DX10 cut-off check needs.
                    if let Some(problems) =
                        dds_header_problems(&entry.data, entry.data.len() as u64)
                    {
                        collector.push(
                            FindingKind::InvalidDdsHeader,
                            entry.name.clone(),
                            Origin::Pak(pak_rel.to_owned()),
                            problems,
                        );
                    }
                    dds.observe_header(
                        &entry.name.clone(),
                        &entry.data,
                        entry.data.len() as u64,
                        &Origin::Pak(pak_rel.to_owned()),
                        &entry.name.clone(),
                    );
                } else if in_tables(&entry.name) && ends_with_ignore_case(&entry.name, ".tbl") {
                    check_tbl_bytes(
                        collector,
                        &entry.data,
                        entry.name.clone(),
                        Origin::Pak(pak_rel.to_owned()),
                    );
                } else if ends_with_ignore_case(&entry.name, ".xsd") {
                    // Collected above for the schema pass.
                } else {
                    check_table_xml(
                        collector,
                        report,
                        lang,
                        scan,
                        (entry.name, Origin::Pak(pak_rel.to_owned()), pak_path),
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
mod tests;

/// `<stem>-part<N>.pak` sets among Data paks: indices
/// must start at 0, be contiguous, share one width, and
/// the unsplit `<stem>.pak` must not ship beside parts.
/// `zzz_<modid>_loose.pak` (optionally split `-part<N>`):
/// the loose-overrides-last naming. One warning per such
/// pak, detail naming what interacts in this mod: patch
/// tables inside it (their `__<modid>` application under
/// zzz ordering is part of the unproven claim), split
/// parts (order stays lexicographic across parts), and
/// sibling Data paks (Workshop allows one; single-pak
/// export refuses the combination).
fn check_loose_overrides_paks(
    collector: &mut Collector,
    data_pak_names: &[String],
    scan: &ScanState,
) {
    for name in data_pak_names {
        let file = name.rsplit('/').next().unwrap_or(name);
        let stem = file
            .rsplit_once('.')
            .map_or(file, |(stem, _)| stem)
            .to_ascii_lowercase();
        let base = stem
            .rsplit_once("-part")
            .filter(|(_, part)| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
            .map_or(stem.as_str(), |(base, _)| base);
        if !(base.starts_with("zzz_") && base.ends_with("_loose")) {
            continue;
        }
        let mut notes: Vec<String> = Vec::new();
        let patch_tables = scan
            .pak_inner_paths
            .values()
            .filter(|(inner, paks)| paks.contains(name) && is_patch_table_name(inner))
            .count();
        if patch_tables > 0 {
            notes.push(format!(
                "{patch_tables} patch table(s) inside it (patch application under zzz ordering unproven)"
            ));
        }
        if base != stem {
            notes.push("split part (zzz_ prefix kept, part order lexicographic)".into());
        }
        if data_pak_names.len() > 1 {
            notes.push(format!(
                "{} Data paks total (Steam Workshop allows one; single-Data-pak export refuses loose-overrides-last)",
                data_pak_names.len()
            ));
        }
        collector.push(
            FindingKind::LooseOverridesPak,
            name.clone(),
            Origin::Pak(name.clone()),
            if notes.is_empty() {
                "no patch tables, split parts or sibling Data paks interact here".into()
            } else {
                notes.join("; ")
            },
        );
    }
}

fn check_pak_split_sets(collector: &mut Collector, data_pak_names: &[String]) {
    let mut sets: BTreeMap<String, Vec<(u64, usize, String)>> = BTreeMap::new();
    let mut unsplit: BTreeSet<String> = BTreeSet::new();
    for rel in data_pak_names {
        let file = rel.rsplit('/').next().unwrap_or(rel);
        let Some(stem) = file
            .rsplit_once('.')
            .map(|(stem, _)| stem)
            .filter(|_| ends_with_ignore_case(file, ".pak"))
        else {
            continue;
        };
        match stem.rsplit_once("-part") {
            Some((base, index))
                if !base.is_empty()
                    && !index.is_empty()
                    && index.bytes().all(|b| b.is_ascii_digit()) =>
            {
                if let Ok(n) = index.parse::<u64>() {
                    sets.entry(base.to_ascii_lowercase()).or_default().push((
                        n,
                        index.len(),
                        rel.clone(),
                    ));
                }
            }
            _ => {
                unsplit.insert(stem.to_ascii_lowercase());
            }
        }
    }
    for (base, mut parts) in sets {
        parts.sort();
        let indices: Vec<u64> = parts.iter().map(|(n, _, _)| *n).collect();
        let expected: Vec<u64> = (0..parts.len() as u64).collect();
        let widths: BTreeSet<usize> = parts.iter().map(|(_, w, _)| *w).collect();
        let mut problems = Vec::new();
        if indices != expected {
            problems.push(format!(
                "part indices {indices:?}, expected 0..{} contiguous",
                parts.len()
            ));
        }
        if widths.len() > 1 {
            problems.push("mixed part index widths break lexicographic load order".to_owned());
        }
        if unsplit.contains(&base) {
            problems.push(format!(
                "unsplit {base}.pak ships beside its parts (duplicate/shadowed entries)"
            ));
        }
        if !problems.is_empty() {
            collector.push(
                FindingKind::IncompletePakSplit,
                format!("Data/{base}-part*.pak"),
                Origin::Loose,
                problems.join("; "),
            );
        }
    }
}
