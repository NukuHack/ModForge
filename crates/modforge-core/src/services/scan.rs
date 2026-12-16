use super::items::{read_items_from_root, GenericItems, SeenItems};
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
// XML/.ent through the XML parser (counting extracted items), JSON
// through serde_json, and any other text (Lua, cfg, …) through the
// text decoder with a binary sniff for unknown extensions.

/// What a parsed entry turned out to be (was a magic `&'static str`
/// kind string). Ordered for the report's `BTreeMap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScanKind {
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

/// Extension after the last dot, `None` when there is none (was an
/// empty-string sentinel).
fn extension_of(name: &str) -> Option<&str> {
    let file = name.rsplit('/').next().unwrap_or(name);
    file.rfind('.').filter(|&i| i > 0).map(|i| &file[i + 1..])
}

/// Obvious binary payload: skipped without decompression, still
/// counted as not parsed. Split-DDS parts (`.1`, `.2`, …, `.a`)
/// count too.
fn is_obvious_binary(name: &str) -> bool {
    let Some(ext) = extension_of(name) else {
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
fn parse_json_lenient(data: &[u8]) -> Result<serde_json::Value, serde_json::Error> {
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
    let raw_ext = extension_of(name).unwrap_or("");
    let ext = if raw_ext.bytes().any(|b| b.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(raw_ext.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(raw_ext)
    };
    match ext.as_ref() {
        // .mtl material files are XML too (5k+ of them in the game)
        "xml" | "ent" | "manifest" | "ui" | "mtl" => {
            let root = parse(data).ok_or(ScanFailureReason::XmlParseFailed)?;
            let mut items = Vec::new();
            let mut seen = SeenItems::new();
            read_items_from_root(
                &root,
                &ItemPath::new(None, name),
                &mut items,
                &mut seen,
                GenericItems::Include,
            );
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
            .map(|_| (ScanKind::Json, 0))
            .map_err(|e| ScanFailureReason::Message(format!("JSON parse failed: {e}"))),
        "lua" => decode_text(data)
            .map(|_| (ScanKind::Lua, 0))
            .ok_or(ScanFailureReason::NotValidText),
        "cfg" | "ini" => decode_text(data)
            .map(|text| {
                let _ = crate::cfg::CfgDocument::parse(&text);
                (ScanKind::Cfg, 0)
            })
            .ok_or(ScanFailureReason::NotValidText),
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
    if let Err(e) = opened {
        // The pak never opened (or blew the entry cap): every file
        // in it counts as not parsed, named when the index reads.
        let reason = ScanFailureReason::Message(format!("could not open pak: {e}"));
        let failed = match crate::pak::entry_names(pak) {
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
        extension_of(&p.to_string_lossy()).is_some_and(|ext| ext.eq_ignore_ascii_case("pak"))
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
    let old: std::collections::HashSet<String> =
        serde_json::from_str::<serde_json::Value>(snapshot_json)
            .ok()
            .and_then(|doc| doc.get("sources")?.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .flat_map(|source| {
                let name = source
                    .get("source")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                source
                    .get("failures")
                    .and_then(serde_json::Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(move |failure| {
                        Some(format!(
                            "{name}: {} — {}",
                            failure.get("name")?.as_str()?,
                            failure.get("reason")?.as_str()?
                        ))
                    })
            })
            .collect();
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
}
