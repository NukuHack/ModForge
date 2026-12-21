//! Pure CLI argument parsing: `parse_args(argv) -> Command`.
//! The binary crate only formats/executes; every usage error
//! (exit 2) is decided here and unit-tested, instead of being
//! interleaved with I/O in `main.rs`/`tex_cli.rs`. Error
//! strings are the full stderr line, exactly as printed
//! before the move (some carry the `error: ` prefix, some
//! are bare `usage: …`).

use crate::image::KcdDirection;
use crate::tex::convert::Options;
use std::path::PathBuf;

#[derive(Debug)]
pub enum Command {
    Gui,
    Version,
    Help,
    Settings,
    Set {
        key: String,
        value: String,
    },
    Tex(TexCommand),
    ScanPaks(Box<ScanArgs>),
    ScanHelp,
    ExportPlan(String),
    ListMods {
        json: bool,
    },
    Conflicts {
        json: bool,
    },
    Validate {
        folder: PathBuf,
        json: bool,
    },
    /// Child-process RAR extraction. The binary intercepts
    /// this before `parse_args` so non-UTF8 paths survive
    /// (`args_os`); parsed here too so the shape is tested.
    ExtractRar {
        archive: String,
        staging: String,
    },
}

#[derive(Debug)]
pub enum TexCommand {
    Help,
    Version,
    Info(PathBuf),
    Convert {
        direction: KcdDirection,
        input: PathBuf,
        output: Option<PathBuf>,
        recursive: bool,
        opts: Options,
    },
}

/// `--scan-paks` display filters (totals stay complete).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ScanFilter {
    pub summary: bool,
    pub by_ext: bool,
    pub failed_only: bool,
    pub hide_skipped: bool,
    /// Stored pre-lowercased.
    pub grep: Option<String>,
    pub exts: Vec<String>,
    pub skip_exts: Vec<String>,
    pub limit: Option<usize>,
}

impl ScanFilter {
    #[must_use]
    pub fn shows(&self, failure: &crate::services::PakScanFailure) -> bool {
        if self.hide_skipped && failure.reason.is_skipped() {
            return false;
        }
        if let Some(grep) = &self.grep {
            // Check both fields without building a haystack
            // string per failure.
            let reason = failure.reason.to_string();
            let hit = crate::util::contains_ignore_case(&failure.name, grep)
                || crate::util::contains_ignore_case(&reason, grep)
                || (grep.contains(' ')
                    && format!("{} {}", failure.name, failure.reason)
                        .to_lowercase()
                        .contains(grep.as_str()));
            if !hit {
                return false;
            }
        }
        let ext = crate::util::extension_of(&failure.name).unwrap_or("");
        if !self.exts.is_empty() && !self.exts.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
            return false;
        }
        if self.skip_exts.iter().any(|e| {
            e.eq_ignore_ascii_case(ext)
                // `--skip-ext dds` also skips split parts
                // (x.dds.1, x.dds.1a, x.dds.a).
                || (e.eq_ignore_ascii_case("dds")
                    && crate::util::contains_ignore_case(&failure.name, ".dds."))
        }) {
            return false;
        }
        true
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ScanArgs {
    pub path: Option<String>,
    pub filter: ScanFilter,
    pub audit_unused: bool,
    pub audit_json: bool,
    pub snapshot: Option<String>,
    pub diff: Option<String>,
}

impl ScanArgs {
    /// Flag-combination validation. Separate from parsing so
    /// the caller keeps its error order (root resolution —
    /// a runtime error — before these usage errors).
    pub fn validate(&self) -> Result<(), String> {
        if self.audit_json && !self.audit_unused {
            return Err("error: --json only applies with --audit-unused".into());
        }
        if self.audit_unused && (self.snapshot.is_some() || self.diff.is_some()) {
            return Err("error: --audit-unused cannot combine with --snapshot/--diff".into());
        }
        let f = &self.filter;
        if self.audit_unused
            && (f.summary
                || f.by_ext
                || f.failed_only
                || f.hide_skipped
                || f.grep.is_some()
                || !f.exts.is_empty()
                || !f.skip_exts.is_empty())
        {
            // Display filters were parsed then silently dropped
            // in audit mode; only --limit/--json apply there.
            return Err(
                "error: --audit-unused takes only --limit/--json; display filters do not apply"
                    .into(),
            );
        }
        if let (Some(snapshot), Some(diff)) = (&self.snapshot, &self.diff)
            && snapshot == diff
        {
            return Err("error: --snapshot and --diff must be different files".into());
        }
        Ok(())
    }
}

/// Parse the full argv (argv[0] included: invoked as
/// `modforge-tex`, the rest is the tex CLI).
pub fn parse_args(argv: &[String]) -> Result<Command, String> {
    let argv0 = argv.first().map_or("", String::as_str);
    let args = argv.get(1..).unwrap_or(&[]);
    // The tex personality is the binary's own name, not any
    // path component: `/home/modforge-tex-backup/ModForge`
    // is the GUI.
    let argv0_name = argv0.rsplit(['/', '\\']).next().unwrap_or(argv0);
    let argv0_stem = argv0_name
        .strip_suffix(".exe")
        .or_else(|| argv0_name.strip_suffix(".EXE"))
        .unwrap_or(argv0_name);
    if argv0_stem.eq_ignore_ascii_case("modforge-tex") {
        return parse_tex(args).map(Command::Tex);
    }
    // Argument-less commands reject trailing junk instead of
    // silently ignoring it (a typo'd flag must not look like
    // success in scripts/CI).
    if matches!(
        args.first().map(String::as_str),
        Some("--version" | "-V" | "--help" | "-h" | "--settings")
    ) && args.len() > 1
    {
        return Err(format!(
            "unexpected extra argument '{}' (try --help)",
            args[1]
        ));
    }
    match args.first().map(String::as_str) {
        None => Ok(Command::Gui),
        Some("--version" | "-V") => Ok(Command::Version),
        Some("--help" | "-h") => Ok(Command::Help),
        Some("--settings") => Ok(Command::Settings),
        Some("tex") => parse_tex(&args[1..]).map(Command::Tex),
        Some("--scan-paks") => parse_scan(&args[1..]),
        Some("--export-plan") => match &args[1..] {
            [mod_id] => Ok(Command::ExportPlan(mod_id.clone())),
            _ => Err("usage: ModForge --export-plan <mod-id>".into()),
        },
        Some("--list-mods") => {
            json_flag(&args[1..], "--list-mods").map(|json| Command::ListMods { json })
        }
        Some("--conflicts") => {
            json_flag(&args[1..], "--conflicts").map(|json| Command::Conflicts { json })
        }
        Some("--validate") => crate::validate::parse_validate_args(&args[1..])
            .map(|(folder, json)| Command::Validate { folder, json })
            .ok_or_else(|| "usage: ModForge --validate <mod-folder> [--json]".to_owned()),
        Some("--set") => parse_set(&args[1..]),
        Some("--extract-rar") => match &args[1..] {
            [archive, staging] => Ok(Command::ExtractRar {
                archive: archive.clone(),
                staging: staging.clone(),
            }),
            _ => Err("usage: ModForge --extract-rar <archive> <staging-dir>".into()),
        },
        Some(other) => Err(format!("unknown argument: {other} (try --help)")),
    }
}

fn json_flag(args: &[String], cmd: &str) -> Result<bool, String> {
    match args {
        [] => Ok(false),
        [flag] if flag == "--json" => Ok(true),
        _ => Err(format!("error: usage: ModForge {cmd} [--json]")),
    }
}

fn parse_set(args: &[String]) -> Result<Command, String> {
    let (key, value) = match args {
        [pair] => match pair.split_once('=') {
            Some((k, v)) if !k.trim().is_empty() => (k.trim().to_owned(), v.to_owned()),
            _ => {
                return Err("error: expected KEY=VALUE (see: ModForge --settings)".into());
            }
        },
        [key, value] => (key.clone(), value.clone()),
        _ => {
            return Err(
                "usage: ModForge --set KEY=VALUE  (one setting at a time; see --settings)".into(),
            );
        }
    };
    Ok(Command::Set { key, value })
}

/// Value for an option: a following `--flag` is a missing
/// value, not the value (`--snapshot --json` used to write a
/// snapshot literally named `--json`).
fn option_value<'a>(
    iter: &mut std::slice::Iter<'a, String>,
    arg: &str,
    what: &str,
) -> Result<&'a String, String> {
    match iter.next() {
        Some(value) if !value.starts_with("--") => Ok(value),
        _ => Err(format!("error: {arg} needs {what} argument")),
    }
}

fn parse_scan(args: &[String]) -> Result<Command, String> {
    let mut scan = ScanArgs::default();
    let mut iter = args.iter();
    let mut positional_only = false;
    while let Some(arg) = iter.next() {
        if positional_only {
            if scan.path.is_some() {
                return Err(format!("error: unexpected extra argument '{arg}'"));
            }
            scan.path = Some(arg.clone());
            continue;
        }
        match arg.as_str() {
            "--" => positional_only = true,
            "--audit-unused" => scan.audit_unused = true,
            "--json" => scan.audit_json = true,
            "--summary" => scan.filter.summary = true,
            "--by-ext" => scan.filter.by_ext = true,
            "--failed-only" => scan.filter.failed_only = true,
            "--hide-skipped" | "--no-skipped" => scan.filter.hide_skipped = true,
            "--snapshot" | "--diff" => {
                let value = option_value(&mut iter, arg, "a file")?;
                let slot = if arg == "--snapshot" {
                    &mut scan.snapshot
                } else {
                    &mut scan.diff
                };
                if slot.replace(value.clone()).is_some() {
                    return Err(format!("error: {arg} given twice"));
                }
            }
            "--grep" | "--ext" | "--skip-ext" | "--limit" => {
                let what = match arg.as_str() {
                    "--grep" => "a text",
                    "--ext" | "--skip-ext" => "an extension",
                    _ => "a number",
                };
                let value = option_value(&mut iter, arg, what)?;
                match arg.as_str() {
                    "--grep" => {
                        if scan.filter.grep.replace(value.to_lowercase()).is_some() {
                            return Err("error: --grep given twice".into());
                        }
                    }
                    "--ext" | "--skip-ext" => {
                        let target = if arg == "--ext" {
                            &mut scan.filter.exts
                        } else {
                            &mut scan.filter.skip_exts
                        };
                        target.extend(
                            value
                                .split(',')
                                .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                                .filter(|e| !e.is_empty()),
                        );
                    }
                    _ => match value.parse::<usize>() {
                        Ok(n) => {
                            if scan.filter.limit.replace(n).is_some() {
                                return Err("error: --limit given twice".into());
                            }
                        }
                        Err(_) => {
                            return Err("error: --limit needs a number argument".into());
                        }
                    },
                }
            }
            "--help" | "-h" => return Ok(Command::ScanHelp),
            other if other.starts_with("--") => {
                return Err(format!(
                    "error: unknown --scan-paks option '{other}' (try --scan-paks --help)"
                ));
            }
            other => {
                if scan.path.is_some() {
                    return Err(format!("error: unexpected extra argument '{other}'"));
                }
                scan.path = Some(other.to_owned());
            }
        }
    }
    Ok(Command::ScanPaks(Box::new(scan)))
}

fn parse_tex(args: &[String]) -> Result<TexCommand, String> {
    // Argument-less commands and `info` reject trailing junk
    // instead of silently ignoring it.
    let max_args = match args.first().map(String::as_str) {
        Some("info") => 2,
        Some("-h" | "--help" | "help" | "-V" | "--version") => 1,
        _ => usize::MAX,
    };
    if args.len() > max_args {
        return Err(format!(
            "error: unexpected extra argument '{}' (try --help)",
            args[max_args]
        ));
    }
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help" | "help") => Ok(TexCommand::Help),
        Some("-V" | "--version") => Ok(TexCommand::Version),
        Some("info") => args
            .get(1)
            .map(|path| TexCommand::Info(PathBuf::from(path)))
            .ok_or_else(|| "error: info needs a file".to_owned()),
        Some("convert") => parse_tex_convert(&args[1..], KcdDirection::Exporter),
        Some("import") => parse_tex_convert(&args[1..], KcdDirection::Importer),
        Some(other) => Err(format!("error: unknown command '{other}' (try --help)")),
    }
}

fn parse_tex_convert(args: &[String], direction: KcdDirection) -> Result<TexCommand, String> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut recursive = false;
    let mut opts = Options::default();
    let mut it = args.iter();
    let mut positional_only = false;
    while let Some(a) = it.next() {
        if positional_only {
            if input.replace(a.into()).is_some() {
                return Err("error: only one input is allowed".into());
            }
            continue;
        }
        match a.as_str() {
            "--" => positional_only = true,
            "-o" | "--output" => {
                let path = option_value(&mut it, "-o", "a path")?;
                if output.replace(path.into()).is_some() {
                    return Err("error: -o given twice".into());
                }
            }
            "-r" | "--recursive" => recursive = true,
            "--raw" => opts.save_raw_dds = true,
            "--gloss" => opts.separate_gloss = true,
            "--delete" => opts.delete_sources = true,
            "--png" => opts.format = crate::tex::convert::ImageFormat::Png,
            s if s.starts_with('-') => {
                return Err(format!("error: unknown option '{s}'"));
            }
            s => {
                if input.replace(s.into()).is_some() {
                    return Err("error: only one input is allowed".into());
                }
            }
        }
    }
    let input = input.ok_or_else(|| "error: convert needs an input file or folder".to_owned())?;
    Ok(TexCommand::Convert {
        direction,
        input,
        output,
        recursive,
        opts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(parts: &[&str]) -> Vec<String> {
        std::iter::once("ModForge")
            .chain(parts.iter().copied())
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn top_level_shapes() {
        assert!(matches!(parse_args(&argv(&[])), Ok(Command::Gui)));
        assert!(matches!(
            parse_args(&argv(&["--version"])),
            Ok(Command::Version)
        ));
        assert!(matches!(parse_args(&argv(&["-h"])), Ok(Command::Help)));
        assert!(matches!(
            parse_args(&argv(&["--settings"])),
            Ok(Command::Settings)
        ));
        // Trailing junk on argument-less commands is usage, not GUI.
        assert_eq!(
            parse_args(&argv(&["--version", "x"])).unwrap_err(),
            "unexpected extra argument 'x' (try --help)"
        );
        assert_eq!(
            parse_args(&argv(&["--bogus"])).unwrap_err(),
            "unknown argument: --bogus (try --help)"
        );
        assert!(matches!(
            parse_args(&argv(&["--list-mods", "--json"])),
            Ok(Command::ListMods { json: true })
        ));
        parse_args(&argv(&["--list-mods", "--yaml"])).unwrap_err();
        assert!(matches!(
            parse_args(&argv(&["--validate", "Mods/x", "--json"])),
            Ok(Command::Validate { json: true, .. })
        ));
        parse_args(&argv(&["--export-plan"])).unwrap_err();
        parse_args(&argv(&["--export-plan", "a", "b"])).unwrap_err();
    }

    #[test]
    fn set_shapes() {
        match parse_args(&argv(&["--set", "language=hu"])) {
            Ok(Command::Set { key, value }) => {
                assert_eq!((key.as_str(), value.as_str()), ("language", "hu"));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            parse_args(&argv(&["--set", "language", "hu"])),
            Ok(Command::Set { .. })
        ));
        // Value may contain '='; empty key may not.
        assert!(matches!(
            parse_args(&argv(&["--set", "k=a=b"])),
            Ok(Command::Set { .. })
        ));
        parse_args(&argv(&["--set", "=v"])).unwrap_err();
        parse_args(&argv(&["--set"])).unwrap_err();
        parse_args(&argv(&["--set", "a", "b", "c"])).unwrap_err();
    }

    #[test]
    fn scan_shapes_and_validation() {
        let Ok(Command::ScanPaks(scan)) = parse_args(&argv(&[
            "--scan-paks",
            "Data",
            "--summary",
            "--grep",
            "Foo",
            "--ext",
            ".xml,lua",
            "--skip-ext",
            "dds",
            "--limit",
            "5",
        ])) else {
            panic!("scan parse");
        };
        assert_eq!(scan.path.as_deref(), Some("Data"));
        assert!(scan.filter.summary);
        assert_eq!(scan.filter.grep.as_deref(), Some("foo"));
        assert_eq!(scan.filter.exts, ["xml", "lua"]);
        assert_eq!(scan.filter.skip_exts, ["dds"]);
        assert_eq!(scan.filter.limit, Some(5));
        scan.validate().expect("valid scan args");

        parse_args(&argv(&["--scan-paks", "--limit", "x"])).unwrap_err();
        parse_args(&argv(&["--scan-paks", "--grep"])).unwrap_err();
        parse_args(&argv(&["--scan-paks", "a", "b"])).unwrap_err();
        parse_args(&argv(&["--scan-paks", "--bogus"])).unwrap_err();
        assert!(matches!(
            parse_args(&argv(&["--scan-paks", "--help"])),
            Ok(Command::ScanHelp)
        ));
        // Combination rules live in validate(), not parse.
        let Ok(Command::ScanPaks(scan)) = parse_args(&argv(&["--scan-paks", "--json"])) else {
            panic!("scan parse");
        };
        scan.validate().unwrap_err();
        let Ok(Command::ScanPaks(scan)) =
            parse_args(&argv(&["--scan-paks", "--audit-unused", "--summary"]))
        else {
            panic!("scan parse");
        };
        scan.validate().unwrap_err();
        let Ok(Command::ScanPaks(scan)) = parse_args(&argv(&[
            "--scan-paks",
            "--snapshot",
            "a.json",
            "--diff",
            "a.json",
        ])) else {
            panic!("scan parse");
        };
        scan.validate().unwrap_err();
    }

    #[test]
    fn tex_shapes() {
        assert!(matches!(
            parse_args(&argv(&["tex"])),
            Ok(Command::Tex(TexCommand::Help))
        ));
        assert!(matches!(
            parse_args(&argv(&["tex", "info", "a.dds"])),
            Ok(Command::Tex(TexCommand::Info(_)))
        ));
        parse_args(&argv(&["tex", "info"])).unwrap_err();
        parse_args(&argv(&["tex", "info", "a.dds", "b"])).unwrap_err();
        parse_args(&argv(&["tex", "--help", "x"])).unwrap_err();
        parse_args(&argv(&["tex", "bogus"])).unwrap_err();
        let Ok(Command::Tex(TexCommand::Convert {
            direction,
            input,
            output,
            recursive,
            opts,
        })) = parse_args(&argv(&[
            "tex", "import", "in.tif", "-o", "out.dds", "-r", "--png", "--raw",
        ]))
        else {
            panic!("tex convert parse");
        };
        assert_eq!(direction, KcdDirection::Importer);
        assert_eq!(input, PathBuf::from("in.tif"));
        assert_eq!(output, Some(PathBuf::from("out.dds")));
        assert!(recursive && opts.save_raw_dds);
        parse_args(&argv(&["tex", "convert"])).unwrap_err();
        parse_args(&argv(&["tex", "convert", "a", "b"])).unwrap_err();
        parse_args(&argv(&["tex", "convert", "a", "--bogus"])).unwrap_err();
        parse_args(&argv(&["tex", "convert", "a", "-o"])).unwrap_err();
        // Invoked under the legacy binary name.
        let legacy: Vec<String> = ["modforge-tex", "info", "a.dds"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert!(matches!(
            parse_args(&legacy),
            Ok(Command::Tex(TexCommand::Info(_)))
        ));
        let legacy_exe: Vec<String> = [r"C:\tools\modforge-tex.exe", "info", "a.dds"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert!(matches!(
            parse_args(&legacy_exe),
            Ok(Command::Tex(TexCommand::Info(_)))
        ));
        // A path component is not the binary name.
        let gui: Vec<String> = ["/home/modforge-tex-backup/ModForge"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert!(matches!(parse_args(&gui), Ok(Command::Gui)));
        // Value options given twice are usage, not last-wins.
        parse_args(&argv(&["tex", "convert", "a", "-o", "x", "-o", "y"])).unwrap_err();
        parse_args(&argv(&["--scan-paks", "--limit", "1", "--limit", "2"])).unwrap_err();
        parse_args(&argv(&["--scan-paks", "--grep", "a", "--grep", "b"])).unwrap_err();
        parse_args(&argv(&[
            "--scan-paks",
            "--snapshot",
            "a",
            "--snapshot",
            "b",
        ]))
        .unwrap_err();
        // A flag is not an option value; `--` makes the rest
        // positional (dash-named paths).
        parse_args(&argv(&["--scan-paks", "--snapshot", "--json"])).unwrap_err();
        parse_args(&argv(&["--scan-paks", "--grep", "--summary"])).unwrap_err();
        parse_args(&argv(&["tex", "convert", "a", "-o", "--png"])).unwrap_err();
        assert!(matches!(
            parse_args(&argv(&["--scan-paks", "--", "-weird"])),
            Ok(Command::ScanPaks(_))
        ));
        assert!(matches!(
            parse_args(&argv(&["tex", "convert", "--", "-weird.dds"])),
            Ok(Command::Tex(TexCommand::Convert { .. }))
        ));
    }

    #[test]
    fn scan_filter_shows() {
        use crate::services::{PakScanFailure, ScanFailureReason};
        let failure = |name: &str| PakScanFailure {
            name: name.to_owned(),
            reason: ScanFailureReason::SkippedBinary,
        };
        let mut filter = ScanFilter {
            hide_skipped: true,
            ..Default::default()
        };
        assert!(!filter.shows(&failure("a/b.xml")));
        filter.hide_skipped = false;
        filter.exts = vec!["xml".into()];
        assert!(filter.shows(&failure("a/b.XML")));
        assert!(!filter.shows(&failure("a/b.lua")));
        filter.exts.clear();
        filter.skip_exts = vec!["dds".into()];
        assert!(!filter.shows(&failure("a/tex.dds.1a")));
        assert!(filter.shows(&failure("a/tex.png")));
        filter.skip_exts.clear();
        filter.grep = Some("tex".into());
        assert!(filter.shows(&failure("a/TEX.dds")));
    }
}
