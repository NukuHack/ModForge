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
//! Plus the manifest parse check. Nothing is rewritten: the
//! checker only reports (an in-place fix offer is roadmap).
//! The table classification itself ([`classify_table_entry`],
//! [`is_patch_table_name`]) is shared with export, mod merge
//! and the conflict checker so the three cannot drift apart.

use crate::error::{Error, Result};
use crate::paths::existing_child_ci;
use crate::util::ends_with_ignore_case;
use crate::xml::XmlNode;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// PTF patch-table file name: `<table>__<mod>.xml` (or `.tbl`).
/// Anything else under `Libs/Tables` carries a vanilla table
/// name and shadows the base game's table of that name.
#[must_use]
pub fn is_patch_table_name(rel: &str) -> bool {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    stem.contains("__")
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
    /// A `Data/*.pak` whose central directory cannot be read.
    UnreadablePak,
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
            | Self::InvalidModId => Severity::Warning,
            Self::EmptyPatchTbl => Severity::Info,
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
            Self::UnreadablePak => "unreadable-pak",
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
                "manifest modid is outside the lowercase-letters-and-underscore rule (kept verbatim)"
            }
            Self::UnreadablePak => "pak cannot be read; its entries were not checked",
        }
    }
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
    /// Sorted by severity, then location; duplicates removed.
    pub findings: Vec<Finding>,
}

impl ValidationReport {
    #[must_use]
    pub fn count(&self, severity: Severity) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity() == severity)
            .count()
    }

    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.count(Severity::Error) > 0
    }

    #[must_use]
    pub fn to_text(&self) -> String {
        let mut out = format!(
            "Validate {} (modid: {})\nScanned {} loose file(s), {} pak(s) ({} entries), {} table XML file(s).\n",
            self.mod_dir.display(),
            self.mod_id.as_deref().unwrap_or("unknown"),
            self.loose_files,
            self.paks,
            self.pak_entries,
            self.table_xml_checked,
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
        let _ = writeln!(
            out,
            "Result: {} error(s), {} warning(s), {} info — {}",
            self.count(Severity::Error),
            self.count(Severity::Warning),
            self.count(Severity::Info),
            if self.has_errors() { "FAIL" } else { "OK" }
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
        serde_json::json!({
            "modDir": self.mod_dir.to_string_lossy(),
            "modId": self.mod_id,
            "looseFiles": self.loose_files,
            "paks": self.paks,
            "pakEntries": self.pak_entries,
            "tableXmlChecked": self.table_xml_checked,
            "errors": self.count(Severity::Error),
            "warnings": self.count(Severity::Warning),
            "infos": self.count(Severity::Info),
            "findings": findings,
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
    for arg in args {
        if arg == "--json" && !json {
            json = true;
        } else if arg.starts_with('-') || folder.is_some() {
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
                    path,
                    origin,
                    format!("{dummies} row(s)"),
                );
            }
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
                if !crate::mods::mod_id_valid(&m.id) {
                    collector.push(
                        FindingKind::InvalidModId,
                        "mod.manifest".to_owned(),
                        Origin::Loose,
                        m.id.clone(),
                    );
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

    // Loose files + Data/*.pak. Staging (`_stage/`) is export
    // scratch, never shipped, so it is not checked.
    let mut files = Vec::new();
    crate::pak::collect_files(mod_dir, &mut files);
    files.sort();
    for file in &files {
        let Ok(rel) = file.strip_prefix(mod_dir) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if rel.split('/').any(|c| c.eq_ignore_ascii_case("_stage")) {
            continue;
        }
        let Some(inner) = strip_data_prefix(&rel) else {
            continue; // root/Localization files: not table data
        };
        if ends_with_ignore_case(&rel, ".pak") {
            // Only Data/*.pak mounts; a nested pak is inert.
            if inner.contains('/') {
                continue;
            }
            report.paks += 1;
            check_pak(&mut collector, &mut report, file, &rel);
            continue;
        }
        report.loose_files += 1;
        let size = std::fs::metadata(file).map_or(0, |m| m.len());
        if let Some(kind) = classify_table_entry(inner, size) {
            collector.push(kind, rel.clone(), Origin::Loose, String::new());
        }
        if is_table_xml(inner) {
            match std::fs::read(file) {
                Ok(bytes) => check_table_xml(
                    &mut collector,
                    &mut report,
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

    report.findings = collector.findings;
    report.findings.sort_by(|a, b| {
        a.severity()
            .cmp(&b.severity())
            .then_with(|| {
                a.location()
                    .to_ascii_lowercase()
                    .cmp(&b.location().to_ascii_lowercase())
            })
            .then_with(|| a.kind.cmp(&b.kind))
    });
    Ok(report)
}

/// `Data/<inner>` (any casing) -> `<inner>`; `None` outside `Data/`.
fn strip_data_prefix(rel: &str) -> Option<&str> {
    rel.get(..5)
        .filter(|p| p.eq_ignore_ascii_case("data/"))
        .map(|_| &rel[5..])
}

fn check_pak(
    collector: &mut Collector,
    report: &mut ValidationReport,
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
        if let Some(kind) = classify_table_entry(inner, *size) {
            collector.push(
                kind,
                inner.clone(),
                Origin::Pak(pak_rel.to_owned()),
                String::new(),
            );
        }
    }
    // Decompress table XML only; everything else stayed
    // central-directory data.
    match crate::pak::read_entries_filtered(pak_path, is_table_xml) {
        Ok(xml_entries) => {
            for entry in xml_entries {
                check_table_xml(
                    collector,
                    report,
                    entry.name,
                    Origin::Pak(pak_rel.to_owned()),
                    &entry.data,
                );
            }
        }
        Err(e) => collector.push(
            FindingKind::UnreadablePak,
            pak_rel.to_owned(),
            Origin::Loose,
            format!("table XML entries unreadable: {e}"),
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
            ],
        )
        .unwrap();

        let report = validate_mod_folder(&dir).unwrap();
        assert_eq!(report.mod_id.as_deref(), Some("mymod"));
        assert_eq!(report.paks, 1);
        assert_eq!(report.pak_entries, 5);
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
        // loose + pak crash class are distinct findings
        assert_eq!(
            kinds(&report)
                .iter()
                .filter(|k| **k == FindingKind::EmptyVanillaTbl)
                .count(),
            2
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
    }
}
