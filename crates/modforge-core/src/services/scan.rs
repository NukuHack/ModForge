use super::items::{dedupe_items, read_items_from_root, GenericItems};
use crate::error::Result as CoreResult;
use crate::model::ItemPath;
use crate::xml::parse;
use std::path::{Path, PathBuf};

// ── Full pak scan (`--scan-paks`) ─────────────────────────────────────────
//
// Load *every* pak under a Data/ tree (recursive — Data has folders),
// including the ones normal item loading ignores (scripts, animations,
// sounds, …), plus loose files, and report per pak what parsed and
// what did not. Obvious binary payloads (textures, images, .tbl,
// audio, meshes, …) are skipped without decompressing them but still
// counted as not parsed; everything else is really fed to a parser:
// XML/.ent through the XML parser (counting extracted items), .adb
// through the AnimDB parser (counting fragments), JSON
// through serde_json, and any other text (Lua, cfg, …) through the
// text decoder with a binary sniff for unknown extensions.

/// What a parsed entry turned out to be (was a magic `&'static str`
/// kind string). Ordered for the report's `BTreeMap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScanKind {
    Adb,
    Mtl,
    BlendSpace,
    CharacterDefinition,
    GameXml,
    Prefab,
    Skald,
    Commands,
    Xml,
    Ent,
    Json,
    Lua,
    Cfg,
    Text,
}

impl ScanKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            ScanKind::Adb => "adb",
            ScanKind::Mtl => "mtl",
            ScanKind::BlendSpace => "bspace",
            ScanKind::CharacterDefinition => "cdf",
            ScanKind::GameXml => "game-xml",
            ScanKind::Skald => "skald",
            ScanKind::Prefab => "prefab",
            ScanKind::Commands => "commands",
            ScanKind::Xml => "xml",
            ScanKind::Ent => "ent",
            ScanKind::Json => "json",
            ScanKind::Lua => "lua",
            ScanKind::Cfg => "cfg",
            ScanKind::Text => "text",
        }
    }
}

impl std::fmt::Display for ScanKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a scan entry did not parse (was a magic reason string the
/// CLI matched with `starts_with("skipped")`). The common verdicts
/// are unit variants: a full-game scan records ~546k failures,
/// most of them `SkippedBinary`, and none of them allocates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanFailureReason {
    SkippedBinary,
    XmlParseFailed,
    AdbParseFailed,
    MtlParseFailed,
    NotValidText,
    BinaryContent,
    /// Detail-carrying failures (JSON error, unreadable entry/pak).
    Message(String),
}

impl ScanFailureReason {
    #[must_use]
    pub const fn is_skipped(&self) -> bool {
        matches!(self, ScanFailureReason::SkippedBinary)
    }
}

impl std::fmt::Display for ScanFailureReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScanFailureReason::SkippedBinary => f.write_str("skipped (binary/image/table)"),
            ScanFailureReason::XmlParseFailed => f.write_str("XML parse failed"),
            ScanFailureReason::AdbParseFailed => f.write_str("ADB parse failed"),
            ScanFailureReason::MtlParseFailed => f.write_str("MTL parse failed"),
            ScanFailureReason::NotValidText => f.write_str("not valid text"),
            ScanFailureReason::BinaryContent => f.write_str("binary content"),
            ScanFailureReason::Message(message) => f.write_str(message),
        }
    }
}

/// One file the scan could not parse (or deliberately skipped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PakScanFailure {
    pub name: String,
    pub reason: ScanFailureReason,
}

/// Per-pak (or loose-files) scan outcome.
#[derive(Debug, Clone, Default)]
pub struct PakScanReport {
    pub source: String,
    pub parsed: usize,
    /// Items extracted from parsed XML tables/documents.
    pub items: usize,
    pub by_kind: std::collections::BTreeMap<ScanKind, usize>,
    pub failed: Vec<PakScanFailure>,
}

impl PakScanReport {
    #[must_use]
    pub const fn total(&self) -> usize {
        self.parsed + self.failed.len()
    }
    fn fail(&mut self, name: &str, reason: ScanFailureReason) {
        self.failed.push(PakScanFailure {
            name: name.to_owned(),
            reason,
        });
    }
    fn record(&mut self, name: &str, result: Result<(ScanKind, usize), ScanFailureReason>) {
        match result {
            Ok((kind, items)) => {
                self.parsed += 1;
                self.items += items;
                *self.by_kind.entry(kind).or_default() += 1;
            }
            Err(reason) => self.fail(name, reason),
        }
    }
}

/// Totals across a whole scan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PakScanTotals {
    pub sources: usize,
    pub parsed: usize,
    pub items: usize,
    pub failed: usize,
}

const BINARY_EXTENSIONS: &[&str] = &[
    // textures / images
    "dds", "png", "jpg", "jpeg", "tga", "bmp", "webp", "gif", "ico", "tif", "tiff", "psd",
    // binary tables / data
    "tbl", "bin", "dat", "cache", "bak", // audio / video
    "ogg", "mp3", "wav", "bk2", "mp4", "webm", "usm", "fsb", "bank",
    // meshes / animation / engine binary
    "cgf", "cgfm", "cga", "cax", "chr", "skin", "anm", "caf", "dba", "mesh", "img", "swf", "gfx",
    // executables / libraries / fonts
    "exe", "dll", "so", "dylib", "ttf", "otf", "woff", "woff2",
    // level / nav / AI binary (confirmed binary content in full scan)
    "nav", "hdr", "vox", "idx", "sqcb", "tmm", "ocm", "ctc", "bai", "fubar",
    // archives inside archives
    "pak", "zip", "rar", "7z",
];

/// Obvious binary payload: skipped without decompression, still
/// counted as not parsed. Split-DDS parts (`.1`, `.2`, …, `.a`)
/// count too.
fn is_obvious_binary(name: &str) -> bool {
    let Some(ext) = crate::util::extension_of(name) else {
        return false;
    };
    ext.eq_ignore_ascii_case("a")
        // split-DDS parts: .1 .2 … and alpha parts .1a .2a …
        || (!ext.is_empty()
            && ext
                .strip_suffix(['a', 'A'])
                .unwrap_or(ext)
                .bytes()
                .all(|b| b.is_ascii_digit())
            && ext.bytes().next().is_some_and(|b| b.is_ascii_digit()))
        || BINARY_EXTENSIONS
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
}

fn decode_text(data: &[u8]) -> Option<String> {
    // NULs mean it was never text, whatever the extension claimed.
    crate::xml::decode_bytes(data).filter(|t| !t.contains('\0'))
}

/// Game JSON allows trailing commas (all three Animations/*.json
/// use them); strip commas directly before `]`/`}` outside strings,
/// then parse strictly.
pub fn parse_json_lenient(data: &[u8]) -> Result<serde_json::Value, serde_json::Error> {
    match serde_json::from_slice(data) {
        Ok(value) => Ok(value),
        Err(first) => {
            let Some(text) = decode_text(data) else {
                return Err(first);
            };
            let mut cleaned = String::with_capacity(text.len());
            let mut chars = text.chars();
            let mut in_string = false;
            let mut escaped = false;
            while let Some(c) = chars.next() {
                if in_string {
                    cleaned.push(c);
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == '"' {
                        in_string = false;
                    }
                    continue;
                }
                match c {
                    '"' => {
                        in_string = true;
                        cleaned.push(c);
                    }
                    ',' => {
                        // look ahead past whitespace for ] or }
                        let mut lookahead = chars.clone();
                        let next = lookahead.find(|c| !c.is_whitespace());
                        if !matches!(next, Some(']' | '}')) {
                            cleaned.push(c);
                        }
                    }
                    _ => cleaned.push(c),
                }
            }
            serde_json::from_str(&cleaned)
        }
    }
}

/// Try to parse one entry. Ok((kind, items extracted)) or Err(reason).
fn classify_entry(name: &str, data: &[u8]) -> Result<(ScanKind, usize), ScanFailureReason> {
    let raw_ext = crate::util::extension_of(name).unwrap_or("");
    let ext = if raw_ext.bytes().any(|b| b.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(raw_ext.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(raw_ext)
    };
    match ext.as_ref() {
        "adb" => {
            let db = crate::adb::AnimDb::parse(data).ok_or(ScanFailureReason::AdbParseFailed)?;
            Ok((ScanKind::Adb, db.fragment_count()))
        }
        // .mtl material files (5k+ of them in the game) parse
        // through the typed material parser, counting materials
        // including sub-materials.
        "mtl" => {
            let file = crate::material::MaterialFile::parse(data)
                .ok_or(ScanFailureReason::MtlParseFailed)?;
            Ok((ScanKind::Mtl, file.material_count()))
        }
        "bspace" | "comb" => {
            let file =
                crate::formats::BlendSpace::parse(data).ok_or(ScanFailureReason::XmlParseFailed)?;
            Ok((ScanKind::BlendSpace, file.animation_names().len()))
        }
        "cdf" => {
            let file = crate::formats::CharacterDefinition::parse(data)
                .ok_or(ScanFailureReason::XmlParseFailed)?;
            Ok((ScanKind::CharacterDefinition, file.attachments().len()))
        }
        "xml" | "ent" | "manifest" | "ui" => {
            let root = parse(data).ok_or(ScanFailureReason::XmlParseFailed)?;
            if let Some(prefab) = crate::formats::Prefab::from_root(&root, true) {
                return Ok((ScanKind::Prefab, prefab.objects().len()));
            }
            if let Some(commands) = crate::formats::CommandList::from_root(&root, true) {
                return Ok((ScanKind::Commands, commands.commands.len()));
            }
            if crate::formats::KNOWN_COMMANDS.contains(&root.tag.as_str())
                && let Some(commands) = crate::formats::CommandList::parse(data)
            {
                return Ok((ScanKind::Commands, commands.commands.len()));
            }
            if let Some(skald) = crate::formats::SkaldDatabase::from_root(&root, true) {
                return Ok((ScanKind::Skald, skald.entries.len()));
            }
            if root.tag != "database"
                && let Some(doc) = crate::formats::GameXml::from_root(&root, true)
            {
                return Ok((ScanKind::GameXml, doc.entry_count()));
            }
            let mut items = Vec::new();
            read_items_from_root(
                &root,
                &ItemPath::new(None, name),
                &mut items,
                GenericItems::Include,
            );
            let items = dedupe_items(items);
            if items.is_empty()
                && let Some(doc) = crate::formats::GameXml::from_root(&root, true)
            {
                return Ok((ScanKind::GameXml, doc.entry_count()));
            }
            Ok((
                if ext == "ent" {
                    ScanKind::Ent
                } else {
                    ScanKind::Xml
                },
                items.len(),
            ))
        }
        "json" => parse_json_lenient(data)
            .map(|value| {
                let entries = crate::formats::AnimJson::from_value(&value)
                    .map_or(0, |json| json.entries.len());
                (ScanKind::Json, entries)
            })
            .map_err(|e| ScanFailureReason::Message(format!("JSON parse failed: {e}"))),
        // Lua/cfg get a real syntax check, not just a decode:
        // a broken script/config used to report as parsed.
        "lua" => {
            let text = decode_text(data).ok_or(ScanFailureReason::NotValidText)?;
            let problems = crate::lua::syntax_problems(&text);
            if problems.is_empty() {
                Ok((ScanKind::Lua, 0))
            } else {
                Err(ScanFailureReason::Message(format!(
                    "Lua syntax failed: {}",
                    problems.join("; ")
                )))
            }
        }
        "cfg" | "ini" => {
            let text = decode_text(data).ok_or(ScanFailureReason::NotValidText)?;
            let problems = if ext == "ini" {
                crate::cfg::ini_syntax_problems(&text)
            } else {
                crate::cfg::syntax_problems(&text)
            };
            if problems.is_empty() {
                Ok((ScanKind::Cfg, 0))
            } else {
                Err(ScanFailureReason::Message(format!(
                    "{} syntax failed: {}",
                    ext.to_uppercase(),
                    problems.join("; ")
                )))
            }
        }
        // .dtd is a DTD, not an XML document; it is plain text
        "txt" | "md" | "csv" | "tsv" | "html" | "htm" | "css" | "js" | "properties" | "log"
        | "dtd" => decode_text(data)
            .map(|_| (ScanKind::Text, 0))
            .ok_or(ScanFailureReason::NotValidText),
        _ => {
            // Unknown or no extension: really try. Sniff the content.
            let Some(text) = decode_text(data) else {
                return Err(ScanFailureReason::BinaryContent);
            };
            let trimmed = text.trim_start_matches('\u{feff}').trim_start();
            if trimmed.starts_with('<') {
                return parse(data)
                    .map(|_| (ScanKind::Xml, 0))
                    .ok_or(ScanFailureReason::XmlParseFailed);
            }
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                return parse_json_lenient(data)
                    .map(|_| (ScanKind::Json, 0))
                    .map_err(|e| ScanFailureReason::Message(format!("JSON parse failed: {e}")));
            }
            Ok((ScanKind::Text, 0))
        }
    }
}

fn scan_entries(
    source: String,
    names: &[String],
    mut read: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> PakScanReport {
    let mut report = PakScanReport {
        source,
        ..PakScanReport::default()
    };
    for name in names {
        if is_obvious_binary(name) {
            report.fail(name, ScanFailureReason::SkippedBinary);
            continue;
        }
        match read(name) {
            Ok(data) => report.record(name, classify_entry(name, &data)),
            Err(reason) => {
                report.fail(
                    name,
                    ScanFailureReason::Message(format!("could not read entry: {reason}")),
                );
            }
        }
    }
    report
}

fn scan_one_pak(pak: &Path, root: &Path) -> PakScanReport {
    let source = pak
        .strip_prefix(root)
        .unwrap_or(pak)
        .to_string_lossy()
        .replace('\\', "/");
    // Stream entry by entry: decompress only parse candidates
    // (binary payloads are counted from their names alone, so
    // sounds/textures paks stay cheap), classify each candidate
    // before the next is read, and never hold a whole pak's
    // candidates in RAM. Duplicate entry names each get their own
    // verdict instead of overwriting one another in a map.
    let mut report = PakScanReport {
        source,
        ..PakScanReport::default()
    };
    let opened = crate::pak::read_entries_each(
        pak,
        |name| !is_obvious_binary(name),
        |name, data| match data {
            None => report.fail(name, ScanFailureReason::SkippedBinary),
            Some(Err(e)) => report.fail(
                name,
                ScanFailureReason::Message(format!("could not read entry: {e}")),
            ),
            Some(Ok(data)) => report.record(name, classify_entry(name, &data)),
        },
    );
    finish_scan_report(report, opened, || crate::pak::entry_names(pak))
}

/// A mid-pak failure keeps the partial verdicts already
/// recorded (plus one whole-pak failure naming the error)
/// instead of discarding them and recounting every entry as
/// failed. Only a pak that produced nothing (never opened /
/// entry cap) reports every indexed entry, or the whole pak.
fn finish_scan_report(
    mut report: PakScanReport,
    opened: CoreResult<()>,
    entry_names: impl FnOnce() -> CoreResult<Vec<String>>,
) -> PakScanReport {
    if let Err(e) = opened {
        if report.total() > 0 {
            report.fail(
                "(whole pak)",
                ScanFailureReason::Message(format!(
                    "pak failed mid-scan, partial results kept: {e}"
                )),
            );
            return report;
        }
        let reason = ScanFailureReason::Message(format!("could not open pak: {e}"));
        let failed = match entry_names() {
            Ok(names) if !names.is_empty() => names
                .into_iter()
                .map(|name| PakScanFailure {
                    name,
                    reason: reason.clone(),
                })
                .collect(),
            _ => vec![PakScanFailure {
                name: "(whole pak)".to_owned(),
                reason,
            }],
        };
        return PakScanReport {
            source: report.source,
            failed,
            ..PakScanReport::default()
        };
    }
    report
}

/// Scan every `.pak` under `root` recursively, plus loose files,
/// calling `on_report` after each pak so callers can print progress
/// as it goes. Returns totals.
pub fn scan_all_paks(root: &Path, on_report: &mut dyn FnMut(&PakScanReport)) -> PakScanTotals {
    // A single .pak file scans just itself (re-checking one pak from
    // a full report without rescanning the whole Data/ tree).
    if root.is_file() {
        let parent = root.parent().unwrap_or(root);
        let report = scan_one_pak(root, parent);
        let totals = PakScanTotals {
            sources: 1,
            parsed: report.parsed,
            items: report.items,
            failed: report.failed.len(),
        };
        on_report(&report);
        return totals;
    }
    let mut files = Vec::new();
    crate::pak::collect_files(root, &mut files);
    files.sort();
    let (paks, loose): (Vec<PathBuf>, Vec<PathBuf>) = files.into_iter().partition(|p| {
        crate::util::extension_of(&p.to_string_lossy())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pak"))
    });
    let mut totals = PakScanTotals::default();
    let mut emit = |report: PakScanReport, totals: &mut PakScanTotals| {
        totals.sources += 1;
        totals.parsed += report.parsed;
        totals.items += report.items;
        totals.failed += report.failed.len();
        on_report(&report);
    };
    for pak in &paks {
        let report = scan_one_pak(pak, root);
        emit(report, &mut totals);
    }
    if !loose.is_empty() {
        let names: Vec<String> = loose
            .iter()
            .map(|p| {
                p.strip_prefix(root)
                    .unwrap_or(p)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        let by_name: std::collections::HashMap<&str, &PathBuf> =
            names.iter().map(String::as_str).zip(loose.iter()).collect();
        let report = scan_entries("(loose files)".to_owned(), &names, |name| {
            by_name
                .get(name)
                .ok_or_else(|| "missing loose file".to_owned())
                .and_then(|path| std::fs::read(path).map_err(|e| e.to_string()))
        });
        emit(report, &mut totals);
    }
    totals
}

// ── Game-patch regression snapshot ────────────────────────────────────────
//
// A snapshot is the scan summary worth keeping between game
// patches: per-source counts plus every non-skipped failure
// (the ~546k skipped binaries are noise). Diffing a fresh scan
// against the previous snapshot surfaces parser breakage a
// patch introduced, which CI cannot check without game files.

/// Serialize scan reports as a snapshot JSON document.
#[must_use]
pub fn scan_snapshot_json(reports: &[PakScanReport], totals: &PakScanTotals) -> String {
    let sources: Vec<serde_json::Value> = reports
        .iter()
        .map(|report| {
            let by_kind: serde_json::Map<String, serde_json::Value> = report
                .by_kind
                .iter()
                .map(|(kind, count)| (kind.as_str().to_owned(), serde_json::json!(count)))
                .collect();
            let failures: Vec<serde_json::Value> = report
                .failed
                .iter()
                .filter(|failure| !failure.reason.is_skipped())
                .map(|failure| {
                    serde_json::json!({
                        "name": failure.name,
                        "reason": failure.reason.to_string(),
                    })
                })
                .collect();
            serde_json::json!({
                "source": report.source,
                "parsed": report.parsed,
                "items": report.items,
                "by_kind": by_kind,
                "failed": report.failed.len(),
                "failures": failures,
            })
        })
        .collect();
    let doc = serde_json::json!({
        "format": 1,
        "totals": {
            "sources": totals.sources,
            "parsed": totals.parsed,
            "items": totals.items,
            "failed": totals.failed,
        },
        "sources": sources,
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

/// Failures in `reports` that the snapshot at `snapshot_json`
/// did not have, as `source: name — reason` lines. An
/// unparseable snapshot diffs against empty (everything is new)
/// rather than hiding breakage behind a format error.
#[must_use]
pub fn scan_snapshot_new_failures(snapshot_json: &str, reports: &[PakScanReport]) -> Vec<String> {
    // Borrow the parsed snapshot: cloning the sources and
    // per-source failures arrays deep-copied every failure
    // object just to format its name/reason into the set.
    let doc = serde_json::from_str::<serde_json::Value>(snapshot_json).ok();
    let old: std::collections::HashSet<String> = doc
        .as_ref()
        .and_then(|doc| doc.get("sources")?.as_array())
        .map_or_else(std::collections::HashSet::new, |sources| {
            sources
                .iter()
                .flat_map(|source| {
                    let name = source
                        .get("source")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default();
                    source
                        .get("failures")
                        .and_then(serde_json::Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(move |failure| {
                            Some(format!(
                                "{name}: {} — {}",
                                failure.get("name")?.as_str()?,
                                failure.get("reason")?.as_str()?
                            ))
                        })
                })
                .collect()
        });
    let mut new = Vec::new();
    for report in reports {
        for failure in report
            .failed
            .iter()
            .filter(|failure| !failure.reason.is_skipped())
        {
            let line = format!("{}: {} — {}", report.source, failure.name, failure.reason);
            if !old.contains(&line) {
                new.push(line);
            }
        }
    }
    new
}

// ── Accepted-but-unused audit (`--scan-paks --audit-unused`) ─────────────
//
// The scan above proves files *parse*. This audit answers the next
// question: which parsed files does ModForge not actually *use* yet?
// XML that yields no typed items (and is not a known-used shape like
// a localization table, entity or manifest), JSON (no game JSON is
// consumed yet), unknown table rows inside otherwise-used XML, and
// .adb/.mtl shapes that differ from the examples the parsers
// were built from. Findings are grouped by shape signature with a few example
// paths each, so a full-game run stays readable and shareable.

/// What kind of accepted-but-unused (or novel) data a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AuditCategory {
    // Declaration order is report order: actionable first,
    // the xml-unused bulk last.
    ParseFailed,
    XmlUnknownRows,
    AdbNovel,
    MtlNovel,
    FormatNovel,
    JsonUnused,
    XmlUnused,
}

impl AuditCategory {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            AuditCategory::XmlUnused => "xml-unused",
            AuditCategory::XmlUnknownRows => "xml-unknown-rows",
            AuditCategory::JsonUnused => "json-unused",
            AuditCategory::AdbNovel => "adb-novel",
            AuditCategory::MtlNovel => "mtl-novel",
            AuditCategory::FormatNovel => "format-novel",
            AuditCategory::ParseFailed => "parse-failed",
        }
    }
}

/// One shape signature seen in the audit, with example locations
/// (`Pak.pak:inner/path` or a loose relative path).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditFinding {
    pub category: AuditCategory,
    pub signature: String,
    /// Files exhibiting this signature.
    pub count: usize,
    pub examples: Vec<String>,
}

/// Whole-audit outcome.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditReport {
    pub sources: usize,
    /// Candidate entries examined (XML/JSON/ADB family).
    pub checked: usize,
    /// Candidates ModForge already uses as-is.
    pub used: usize,
    /// Candidates with at least one finding.
    pub flagged_files: usize,
    /// Grouped findings, most common first.
    pub findings: Vec<AuditFinding>,
}

enum AuditOutcome {
    Used,
    Ignored,
    Findings(Vec<(AuditCategory, String)>),
}

fn distinct_tags<'a>(nodes: impl Iterator<Item = &'a crate::xml::XmlNode>, cap: usize) -> String {
    let mut tags: Vec<&str> = Vec::new();
    for node in nodes {
        if !tags.contains(&node.tag.as_str()) {
            tags.push(node.tag.as_str());
        }
    }
    if tags.len() > cap {
        format!("{}, … +{} more", tags[..cap].join(", "), tags.len() - cap)
    } else {
        tags.join(", ")
    }
}

/// Unknown table rows in a document: `parent/row` pairs whose row
/// tag has no registered typed entry.
/// Cap a shape list for signatures: ControllerDef files have
/// thousands of distinct fragment rows, which would otherwise
/// make one signature per file, megabytes long.
fn capped_shapes(shapes: &[String]) -> String {
    if shapes.len() > 8 {
        format!("{}, … +{} more", shapes[..8].join(", "), shapes.len() - 8)
    } else {
        shapes.join(", ")
    }
}

fn unknown_row_shapes(root: &crate::xml::XmlNode) -> Vec<String> {
    let mut shapes: Vec<String> = Vec::new();
    let mut seen: crate::util::FastSet<(&str, &str)> = Default::default();
    if crate::model::ItemEntry::by_xml_obj_name(&root.tag).is_some() {
        return shapes; // whole-file item (storm, weapon class, …)
    }
    for table in &root.children {
        for element in &table.children {
            if crate::model::ItemEntry::by_xml_obj_name(&element.tag).is_none()
                && seen.insert((table.tag.as_str(), element.tag.as_str()))
            {
                shapes.push(format!("{}/{}", table.tag, element.tag));
            }
        }
    }
    shapes
}

fn audit_xml(name: &str, ext: &str, data: &[u8]) -> AuditOutcome {
    let Some(root) = parse(data) else {
        // Vanilla has plain-text files with an .xml name
        // (name/position pairs) and genuinely malformed XML
        // (unclosed <Wait>); say which.
        let plain_text = decode_text(data).is_some_and(|text| {
            !text
                .trim_start_matches('\u{feff}')
                .trim_start()
                .starts_with('<')
        });
        return AuditOutcome::Findings(vec![(
            AuditCategory::ParseFailed,
            if plain_text {
                format!(".{ext} not XML (plain text)")
            } else {
                format!(".{ext} XML parse failed")
            },
        )]);
    };
    if root.tag == "AnimDB" {
        return audit_adb_root(&root);
    }
    if root.tag == "Material" {
        return audit_material_root(&root);
    }
    if let Some(prefab) = crate::formats::Prefab::from_root(&root, true) {
        return novel_outcome(prefab.novel_shapes());
    }
    if let Some(commands) = crate::formats::CommandList::from_root(&root, true) {
        return novel_outcome(commands.novel_shapes());
    }
    if crate::formats::KNOWN_COMMANDS.contains(&root.tag.as_str())
        && let Some(commands) = crate::formats::CommandList::parse(data)
    {
        return novel_outcome(commands.novel_shapes());
    }
    if let Some(blend) = crate::formats::BlendSpace::from_root(&root, true) {
        return novel_outcome(blend.novel_shapes());
    }
    if let Some(cdf) = crate::formats::CharacterDefinition::from_root(&root, true) {
        return novel_outcome(cdf.novel_shapes());
    }
    if root.tag == "StatsConfig"
        && let Some(doc) = crate::formats::GameXml::from_root(&root, true)
    {
        // Network stats config; its <stat> rows only
        // coincidentally match the game stat registry, so check
        // it against the game-XML registry before table items.
        return novel_outcome(doc.novel_shapes());
    }
    // Known-used shapes that yield no table items.
    if root.tag == "kcd_mod"
        || (root.tag == "Entity" && root.attr("Name").is_some())
        || (root.tag == "Table" && !crate::localization::parse_table(data).is_empty())
    {
        return AuditOutcome::Used;
    }
    let mut items = Vec::new();
    read_items_from_root(
        &root,
        &ItemPath::new(None, name),
        &mut items,
        GenericItems::Skip,
    );
    let items = dedupe_items(items);
    let unknown_rows = unknown_row_shapes(&root);
    if !items.is_empty() {
        if unknown_rows.is_empty() {
            return AuditOutcome::Used;
        }
        return AuditOutcome::Findings(vec![(
            AuditCategory::XmlUnknownRows,
            format!(
                ".{ext} <{}> unknown rows [{}]",
                root.tag,
                capped_shapes(&unknown_rows)
            ),
        )]);
    }
    if let Some(skald) = crate::formats::SkaldDatabase::from_root(&root, true) {
        return novel_outcome(skald.novel_shapes());
    }
    // Generic game-XML registry, after typed table items so a
    // `database` file with registered rows keeps that verdict.
    if let Some(doc) = crate::formats::GameXml::from_root(&root, true) {
        return novel_outcome(doc.novel_shapes());
    }
    let attrs: Vec<&str> = root.attrs.iter().map(|(n, _)| n.as_str()).collect();
    let mut signature = format!(
        ".{ext} root=<{}> attrs=[{}] children=[{}]",
        root.tag,
        attrs.join(", "),
        distinct_tags(root.children.iter(), 8)
    );
    if !unknown_rows.is_empty() {
        use std::fmt::Write as _;
        let _ = write!(signature, " rows=[{}]", capped_shapes(&unknown_rows));
    }
    AuditOutcome::Findings(vec![(AuditCategory::XmlUnused, signature)])
}

fn audit_adb_root(root: &crate::xml::XmlNode) -> AuditOutcome {
    let Some(db) = crate::adb::AnimDb::from_root(root) else {
        return AuditOutcome::Findings(vec![(
            AuditCategory::ParseFailed,
            ".adb ADB parse failed".to_owned(),
        )]);
    };
    let shapes = db.novel_shapes();
    if shapes.is_empty() {
        AuditOutcome::Used
    } else {
        AuditOutcome::Findings(
            shapes
                .into_iter()
                .map(|shape| (AuditCategory::AdbNovel, shape))
                .collect(),
        )
    }
}

fn audit_material_root(root: &crate::xml::XmlNode) -> AuditOutcome {
    let Some(file) = crate::material::MaterialFile::from_root(root, true) else {
        return AuditOutcome::Findings(vec![(
            AuditCategory::ParseFailed,
            ".mtl MTL parse failed".to_owned(),
        )]);
    };
    let shapes = file.novel_shapes();
    if shapes.is_empty() {
        AuditOutcome::Used
    } else {
        AuditOutcome::Findings(
            shapes
                .into_iter()
                .map(|shape| (AuditCategory::MtlNovel, shape))
                .collect(),
        )
    }
}

fn json_shape(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
            keys.sort_unstable();
            if keys.len() > 12 {
                format!(
                    "object keys=[{}, … +{} more]",
                    keys[..12].join(", "),
                    keys.len() - 12
                )
            } else {
                format!("object keys=[{}]", keys.join(", "))
            }
        }
        serde_json::Value::Array(items) => match items.first() {
            Some(first) => format!("array of {}", json_shape(first)),
            None => "empty array".to_owned(),
        },
        serde_json::Value::String(_) => "string".to_owned(),
        serde_json::Value::Number(_) => "number".to_owned(),
        serde_json::Value::Bool(_) => "bool".to_owned(),
        serde_json::Value::Null => "null".to_owned(),
    }
}

fn novel_outcome(shapes: Vec<String>) -> AuditOutcome {
    if shapes.is_empty() {
        AuditOutcome::Used
    } else {
        AuditOutcome::Findings(
            shapes
                .into_iter()
                .map(|shape| (AuditCategory::FormatNovel, shape))
                .collect(),
        )
    }
}

fn audit_json(data: &[u8]) -> AuditOutcome {
    match parse_json_lenient(data) {
        Ok(value) => match crate::formats::AnimJson::from_value(&value) {
            Some(json) => novel_outcome(json.novel_shapes()),
            None => AuditOutcome::Findings(vec![(
                AuditCategory::JsonUnused,
                format!(".json {}", json_shape(&value)),
            )]),
        },
        Err(_) => AuditOutcome::Findings(vec![(
            AuditCategory::ParseFailed,
            ".json JSON parse failed".to_owned(),
        )]),
    }
}

fn audit_entry(name: &str, data: &[u8]) -> AuditOutcome {
    let raw_ext = crate::util::extension_of(name).unwrap_or("");
    let ext = raw_ext.to_ascii_lowercase();
    match ext.as_str() {
        "adb" => match crate::adb::AnimDb::parse(data) {
            Some(db) => {
                let shapes = db.novel_shapes();
                if shapes.is_empty() {
                    AuditOutcome::Used
                } else {
                    AuditOutcome::Findings(
                        shapes
                            .into_iter()
                            .map(|shape| (AuditCategory::AdbNovel, shape))
                            .collect(),
                    )
                }
            }
            None => AuditOutcome::Findings(vec![(
                AuditCategory::ParseFailed,
                ".adb ADB parse failed".to_owned(),
            )]),
        },
        "mtl" => match crate::material::MaterialFile::parse(data) {
            Some(file) => {
                let shapes = file.novel_shapes();
                if shapes.is_empty() {
                    AuditOutcome::Used
                } else {
                    AuditOutcome::Findings(
                        shapes
                            .into_iter()
                            .map(|shape| (AuditCategory::MtlNovel, shape))
                            .collect(),
                    )
                }
            }
            None => AuditOutcome::Findings(vec![(
                AuditCategory::ParseFailed,
                ".mtl MTL parse failed".to_owned(),
            )]),
        },
        "cdf" => match crate::formats::CharacterDefinition::parse(data) {
            Some(cdf) => novel_outcome(cdf.novel_shapes()),
            None => AuditOutcome::Findings(vec![(
                AuditCategory::ParseFailed,
                ".cdf character definition parse failed".to_owned(),
            )]),
        },
        "bspace" | "comb" => match crate::formats::BlendSpace::parse(data) {
            Some(blend) => novel_outcome(blend.novel_shapes()),
            None => AuditOutcome::Findings(vec![(
                AuditCategory::ParseFailed,
                format!(".{ext} blend space parse failed"),
            )]),
        },
        "xml" | "ent" | "manifest" | "ui" => audit_xml(name, &ext, data),
        "json" => audit_json(data),
        _ => {
            // Unknown/no extension: audit only what sniffs as
            // XML/JSON, like the scan's accepted set.
            let Some(text) = decode_text(data) else {
                return AuditOutcome::Ignored;
            };
            let trimmed = text.trim_start_matches('\u{feff}').trim_start();
            if trimmed.starts_with('<') {
                audit_xml(name, if ext.is_empty() { "(none)" } else { &ext }, data)
            } else if trimmed.starts_with('{') || trimmed.starts_with('[') {
                audit_json(data)
            } else {
                AuditOutcome::Ignored
            }
        }
    }
}

fn audit_candidate(name: &str) -> bool {
    if is_obvious_binary(name) {
        return false;
    }
    match crate::util::extension_of(name) {
        Some(ext) => {
            let ext = ext.to_ascii_lowercase();
            matches!(
                ext.as_str(),
                "adb" | "xml" | "ent" | "manifest" | "ui" | "mtl" | "json"
            ) || !matches!(
                ext.as_str(),
                "lua"
                    | "cfg"
                    | "ini"
                    | "txt"
                    | "md"
                    | "csv"
                    | "tsv"
                    | "html"
                    | "htm"
                    | "css"
                    | "js"
                    | "properties"
                    | "log"
                    | "dtd"
            )
        }
        None => true,
    }
}

/// Audit every pak under `root` (recursive) plus loose files for
/// accepted-but-unused XML/JSON and novel `.adb` shapes.
/// `example_limit` caps example paths kept per signature.
#[must_use]
pub fn audit_all_paks(root: &Path, example_limit: usize) -> AuditReport {
    // Example locations are relative to the parent of `root`, so
    // auditing a game install reads `Data/Scripts.pak:Quests/…`
    // (pak + full inner path, relative to the KCD2 root) instead
    // of just `Scripts.pak:…`.
    let base = if root.is_file() {
        root.parent()
            .and_then(|parent| parent.file_name())
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    } else {
        root.file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    };
    let mut report = AuditReport::default();
    let mut grouped: std::collections::BTreeMap<(AuditCategory, String), AuditFinding> =
        std::collections::BTreeMap::new();
    let mut record =
        |location: String, outcome: AuditOutcome, report: &mut AuditReport| match outcome {
            AuditOutcome::Ignored => {}
            AuditOutcome::Used => {
                report.checked += 1;
                report.used += 1;
            }
            AuditOutcome::Findings(findings) => {
                report.checked += 1;
                report.flagged_files += 1;
                for (category, signature) in findings {
                    let finding =
                        grouped
                            .entry((category, signature.clone()))
                            .or_insert_with(|| AuditFinding {
                                category,
                                signature,
                                count: 0,
                                examples: Vec::new(),
                            });
                    finding.count += 1;
                    if finding.examples.len() < example_limit {
                        finding.examples.push(location.clone());
                    }
                }
            }
        };
    let audit_pak =
        |pak: &Path,
         root: &Path,
         report: &mut AuditReport,
         record: &mut dyn FnMut(String, AuditOutcome, &mut AuditReport)| {
            let rel = pak
                .strip_prefix(root)
                .unwrap_or(pak)
                .to_string_lossy()
                .replace('\\', "/");
            let source = if base.is_empty() {
                rel
            } else {
                format!("{base}/{rel}")
            };
            report.sources += 1;
            let result =
                crate::pak::read_entries_each(pak, audit_candidate, |name, data| match data {
                    Some(Ok(data)) => {
                        let outcome = audit_entry(name, &data);
                        record(format!("{source}:{name}"), outcome, report);
                    }
                    Some(Err(_)) => record(
                        format!("{source}:{name}"),
                        AuditOutcome::Findings(vec![(
                            AuditCategory::ParseFailed,
                            "entry unreadable".to_owned(),
                        )]),
                        report,
                    ),
                    None => {}
                });
            if result.is_err() {
                record(
                    source,
                    AuditOutcome::Findings(vec![(
                        AuditCategory::ParseFailed,
                        "pak unreadable".to_owned(),
                    )]),
                    report,
                );
            }
        };
    if root.is_file() {
        let parent = root.parent().unwrap_or(root);
        audit_pak(root, parent, &mut report, &mut record);
    } else {
        let mut files = Vec::new();
        crate::pak::collect_files(root, &mut files);
        files.sort();
        let (paks, loose): (Vec<PathBuf>, Vec<PathBuf>) = files.into_iter().partition(|p| {
            crate::util::extension_of(&p.to_string_lossy())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pak"))
        });
        for pak in &paks {
            audit_pak(pak, root, &mut report, &mut record);
        }
        if !loose.is_empty() {
            report.sources += 1;
            for path in &loose {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .replace('\\', "/");
                if audit_candidate(&rel) {
                    let location = if base.is_empty() {
                        rel.clone()
                    } else {
                        format!("{base}/{rel}")
                    };
                    match std::fs::read(path) {
                        Ok(data) => {
                            let outcome = audit_entry(&rel, &data);
                            record(location, outcome, &mut report);
                        }
                        Err(_) => record(
                            location,
                            AuditOutcome::Findings(vec![(
                                AuditCategory::ParseFailed,
                                "file unreadable".to_owned(),
                            )]),
                            &mut report,
                        ),
                    }
                }
            }
        }
    }
    let mut findings: Vec<AuditFinding> = grouped.into_values().collect();
    findings.sort_by(|a, b| {
        a.category
            .cmp(&b.category)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.signature.cmp(&b.signature))
    });
    report.findings = findings;
    report
}

/// Human-readable audit report: totals, then findings grouped by
/// category (most common first) with example locations.
#[must_use]
pub fn audit_report_text(report: &AuditReport) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Accepted-but-unused audit: {} source(s), {} candidate file(s) checked, {} already used, {} flagged.",
        report.sources, report.checked, report.used, report.flagged_files
    );
    if report.findings.is_empty() {
        out.push_str("Nothing accepted-but-unused and no novel .adb/.mtl shapes.\n");
        return out;
    }
    // Family summary for the xml-unused bulk: files per root
    // element, so a full-game report triages at a glance.
    let mut families: Vec<(String, usize, usize)> = Vec::new();
    for finding in &report.findings {
        if finding.category != AuditCategory::XmlUnused {
            continue;
        }
        let family = finding
            .signature
            .split(" root=<")
            .nth(1)
            .and_then(|rest| rest.split('>').next())
            .map_or_else(
                || finding.signature.clone(),
                |root| {
                    let ext = finding.signature.split(' ').next().unwrap_or("");
                    format!("{ext} <{root}>")
                },
            );
        match families.iter_mut().find(|(name, _, _)| *name == family) {
            Some((_, files, shapes)) => {
                *files += finding.count;
                *shapes += 1;
            }
            None => families.push((family, finding.count, 1)),
        }
    }
    if !families.is_empty() {
        families.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out.push_str("\nxml-unused families (files, shapes):\n");
        for (family, files, shapes) in &families {
            let _ = writeln!(out, "  {files} file(s), {shapes} shape(s): {family}");
        }
    }
    let mut current: Option<AuditCategory> = None;
    for finding in &report.findings {
        if current != Some(finding.category) {
            current = Some(finding.category);
            let _ = writeln!(out, "\n[{}]", finding.category.as_str());
        }
        let _ = writeln!(out, "  {} × {}", finding.count, finding.signature);
        for example in &finding.examples {
            let _ = writeln!(out, "      e.g. {example}");
        }
    }
    out
}

/// Machine-readable audit report (same content as the text form).
#[must_use]
pub fn audit_report_json(report: &AuditReport) -> String {
    let findings: Vec<serde_json::Value> = report
        .findings
        .iter()
        .map(|finding| {
            serde_json::json!({
                "category": finding.category.as_str(),
                "signature": finding.signature,
                "count": finding.count,
                "examples": finding.examples,
            })
        })
        .collect();
    let doc = serde_json::json!({
        "format": 1,
        "sources": report.sources,
        "checked": report.checked,
        "used": report.used,
        "flagged_files": report.flagged_files,
        "findings": findings,
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    fn report(failures: Vec<PakScanFailure>) -> PakScanReport {
        PakScanReport {
            source: "Tables.pak".to_owned(),
            parsed: 10,
            items: 42,
            by_kind: std::collections::BTreeMap::from([(ScanKind::Xml, 10)]),
            failed: failures,
        }
    }

    #[test]
    fn adb_entries_parse_as_adb_and_count_fragments() {
        let adb = br#"<AnimDB><FragmentList><Door><Fragment GUID="a" /><Fragment GUID="b" /></Door></FragmentList></AnimDB>"#;
        assert_eq!(
            classify_entry("Animations/female_doors.adb", adb),
            Ok((ScanKind::Adb, 2))
        );
        assert_eq!(
            classify_entry("Animations/broken.adb", b"<AnimDB>"),
            Err(ScanFailureReason::AdbParseFailed)
        );
        // XML that is not an AnimDB is a failed .adb, not generic XML.
        assert_eq!(
            classify_entry("Animations/notadb.adb", b"<database />"),
            Err(ScanFailureReason::AdbParseFailed)
        );
    }

    #[test]
    fn audit_flags_unused_xml_json_and_novel_adb_only() {
        let dir = crate::util::temp_dir("audit");
        std::fs::create_dir_all(dir.join("Animations")).unwrap();
        // Used: typed table rows.
        std::fs::write(
            dir.join("perk.xml"),
            r#"<database><perks version="1"><perk perk_id="p1" /></perks></database>"#,
        )
        .unwrap();
        // Used: localization table.
        std::fs::write(
            dir.join("text.xml"),
            "<Table><Row><Cell>k</Cell><Cell>k</Cell><Cell>v</Cell></Row></Table>",
        )
        .unwrap();
        // Unused XML shape, twice (grouped).
        for name in ["a.xml", "b.xml"] {
            std::fs::write(
                dir.join(name),
                r#"<Mystery version="1"><Widget /></Mystery>"#,
            )
            .unwrap();
        }
        // Unknown rows inside an otherwise used table.
        std::fs::write(
            dir.join("mixed.xml"),
            r#"<database><perks version="1"><perk perk_id="p1" /></perks><gadgets><gadget id="g1" /></gadgets></database>"#,
        )
        .unwrap();
        // JSON is accepted but not used yet.
        std::fs::write(dir.join("presets.json"), r#"{"presets": [],}"#).unwrap();
        // Novel ADB shape.
        std::fs::write(
            dir.join("Animations/novel.adb"),
            r#"<AnimDB FragDef="f" TagDef="t"><FragmentList><Idle><Fragment BlendOutDuration="0.2" GUID="g" Tags=""><FutureLayer /></Fragment></Idle></FragmentList></AnimDB>"#,
        )
        .unwrap();
        // Known-shape ADB: used, no finding.
        std::fs::write(
            dir.join("Animations/known.adb"),
            r#"<AnimDB FragDef="f" TagDef="t"><FragmentList><Idle><Fragment BlendOutDuration="0.2" GUID="g" Tags=""><AnimLayer><Blend ExitTime="0" StartTime="0" Duration="0" /></AnimLayer></Fragment></Idle></FragmentList></AnimDB>"#,
        )
        .unwrap();

        let report = audit_all_paks(&dir, 3);
        assert_eq!(report.used, 3, "{report:?}");
        assert_eq!(report.flagged_files, 5, "{report:?}");
        let by_signature: std::collections::HashMap<&str, &AuditFinding> = report
            .findings
            .iter()
            .map(|f| (f.signature.as_str(), f))
            .collect();
        let mystery = by_signature[".xml root=<Mystery> attrs=[version] children=[Widget]"];
        assert_eq!(mystery.category, AuditCategory::XmlUnused);
        assert_eq!(mystery.count, 2);
        assert_eq!(mystery.examples.len(), 2);
        assert_eq!(
            by_signature[".xml <database> unknown rows [gadgets/gadget]"].category,
            AuditCategory::XmlUnknownRows
        );
        assert_eq!(
            by_signature[".json object keys=[presets]"].category,
            AuditCategory::JsonUnused
        );
        assert_eq!(
            by_signature["unknown layer <FutureLayer>"].category,
            AuditCategory::AdbNovel
        );
        let text = audit_report_text(&report);
        assert!(text.contains("[xml-unused]"), "{text}");
        assert!(audit_report_json(&report).contains("\"adb-novel\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapshot_diff_reports_only_new_failures() {
        let old = report(vec![
            PakScanFailure {
                name: "a.xml".to_owned(),
                reason: ScanFailureReason::XmlParseFailed,
            },
            PakScanFailure {
                name: "tex.dds".to_owned(),
                reason: ScanFailureReason::SkippedBinary,
            },
        ]);
        let totals = PakScanTotals {
            sources: 1,
            parsed: 10,
            items: 42,
            failed: 2,
        };
        let snapshot = scan_snapshot_json(&[old], &totals);
        assert!(!snapshot.contains("tex.dds"), "skipped are noise");
        let new = report(vec![
            PakScanFailure {
                name: "a.xml".to_owned(),
                reason: ScanFailureReason::XmlParseFailed,
            },
            PakScanFailure {
                name: "b.xml".to_owned(),
                reason: ScanFailureReason::XmlParseFailed,
            },
        ]);
        assert_eq!(
            scan_snapshot_new_failures(&snapshot, &[new]),
            vec!["Tables.pak: b.xml — XML parse failed".to_owned()]
        );
        // Garbage snapshot: everything counts as new.
        assert_eq!(
            scan_snapshot_new_failures("nope", &[report(vec![])]).len(),
            0
        );
    }

    #[test]
    fn lua_and_cfg_syntax_failures_are_reported() {
        // Broken Lua/cfg used to classify as parsed (decode only).
        classify_entry("a.lua", b"function f()\n").unwrap_err();
        classify_entry("a.lua", b"local s = \"unterminated\n").unwrap_err();
        classify_entry(
            "a.lua",
            b"-- function end in comment
local s = \"end\"
function f() return 1 end
",
        )
        .unwrap();
        classify_entry("a.cfg", b"bind f1\n").unwrap_err();
        classify_entry("a.cfg", b"r_VSync=1\nbind f1 cmd\n").unwrap();
        classify_entry("a.ini", b"[video\n").unwrap_err();
        classify_entry("a.ini", b"[video]\nwidth=1\n").unwrap();
    }

    #[test]
    fn mid_pak_failure_keeps_partial_results() {
        let mut report = PakScanReport {
            source: "x.pak".to_owned(),
            ..PakScanReport::default()
        };
        report.record("a.xml", Ok((ScanKind::Xml, 3)));
        report.fail("b.xml", ScanFailureReason::XmlParseFailed);
        let report = finish_scan_report(report, Err(crate::error::Error::msg("boom")), || {
            panic!("partials exist: entry names must not be re-listed")
        });
        assert_eq!(report.parsed, 1);
        assert_eq!(report.items, 3);
        assert_eq!(report.failed.len(), 2);
        assert_eq!(report.failed[1].name, "(whole pak)");
        // Nothing recorded: every indexed entry fails, as before.
        let report = finish_scan_report(
            PakScanReport {
                source: "x.pak".to_owned(),
                ..PakScanReport::default()
            },
            Err(crate::error::Error::msg("boom")),
            || Ok(vec!["a.xml".to_owned(), "b.xml".to_owned()]),
        );
        assert_eq!(report.failed.len(), 2);
        assert_eq!(report.parsed, 0);
    }
}
