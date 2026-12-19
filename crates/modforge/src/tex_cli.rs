//! `ModForge tex …` — command-line front end of the texture backend,
//! merged into the main binary (formerly the separate modforge-tex tool).
//!
//! ```text
//! ModForge tex convert <file.dds | folder> [-o <out file|folder>] [-r] [--raw] [--gloss] [--delete]
//! ModForge tex info <file.dds>
//! ```
use modforge_core::error::Error;
use modforge_core::tex::convert::{self, Options};
use modforge_core::tex::kcd;
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
ModForge tex - Kingdom Come: Deliverance texture converter

USAGE:
  ModForge tex convert <input> [options]   convert a KCD texture (split .dds + .1..N + .a) to TIFF/PNG
  ModForge tex import <input> [options]    reverse: TIFF/PNG to a KCD split .dds set
  ModForge tex info <file.dds>             show format, size, mip count and companion files
  ModForge tex --version | --help

OPTIONS (convert):
  <input>          a .dds file, or a folder (all .dds inside are converted)
  -o, --output P   output .tif file (single input) or output folder (default: next to the input)
  -r, --recursive  also convert sub-folders (output keeps the folder layout)
      --png        export PNG instead of TIFF (normals: 16-bit PNG)
      --raw        convert: also write the combined, complete .dds
                   import: write one combined .dds instead of split parts
      --gloss      convert: write the alpha/gloss texture as <name>_alpha.tif instead of merging it
                   import: read <name>_alpha.tif/png as the alpha companion
      --delete     delete the source files after a successful conversion
";

/// Conversion direction (was `importer: bool`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum TexDirection {
    Convert,
    Import,
}

/// CLI failure split, same as the main CLI: usage errors
/// exit 2, runtime failures exit 1. Tex used to exit 2 for
/// everything, so scripts could not tell a typo from a
/// failed conversion.
enum CliError {
    Usage(String),
    Runtime(Error),
}

impl From<Error> for CliError {
    fn from(e: Error) -> Self {
        CliError::Runtime(e)
    }
}

impl From<modforge_core::tex::TexError> for CliError {
    fn from(e: modforge_core::tex::TexError) -> Self {
        CliError::Runtime(Error::from(e))
    }
}

fn usage(msg: impl Into<String>) -> CliError {
    CliError::Usage(msg.into())
}

pub fn main_entry(args: &[String]) -> ExitCode {
    match run(args) {
        Ok(code) => code,
        Err(CliError::Usage(msg)) => {
            eprintln!("error: {msg}");
            ExitCode::from(2)
        }
        Err(CliError::Runtime(msg)) => {
            modforge_core::log::LogFile::in_config_dir(&modforge_core::paths::config_dir())
                .error(&msg.to_string());
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<ExitCode, CliError> {
    // Argument-less commands and `info` reject trailing junk
    // instead of silently ignoring it.
    let max_args = match args.first().map(String::as_str) {
        Some("info") => 2,
        Some("-h" | "--help" | "help" | "-V" | "--version") => 1,
        _ => usize::MAX,
    };
    if args.len() > max_args {
        return Err(usage(format!(
            "unexpected extra argument '{}' (try --help)",
            args[max_args]
        )));
    }
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help" | "help") => {
            print!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some("-V" | "--version") => {
            println!("ModForge {}", modforge_core::update::app_version());
            Ok(ExitCode::SUCCESS)
        }
        Some("info") => info(args.get(1).ok_or_else(|| usage("info needs a file"))?),
        Some("convert") => convert_cmd(&args[1..], TexDirection::Convert),
        Some("import") => convert_cmd(&args[1..], TexDirection::Import),
        Some(other) => Err(usage(format!("unknown command '{other}' (try --help)"))),
    }
}

fn info(path: &str) -> Result<ExitCode, CliError> {
    let tex = kcd::load(&PathBuf::from(path))?;
    let (w, h, _) = tex
        .color
        .mip_dimensions(0)
        .map_err(|e| Error::msg(e.to_string()))?;
    println!(
        "file:     {path}\nsize:     {w}x{h}\nmips:     {}\nformat:   {:?}\nparts:    {} extra mip file(s)\nalpha:    {}",
        tex.color.header.mip_map_count.unwrap_or(1),
        tex.color.get_dxgi_format(),
        tex.color_mips.len(),
        if tex.alpha.is_some() { "yes (.a companion)" } else { "no" }
    );
    Ok(ExitCode::SUCCESS)
}

fn convert_cmd(args: &[String], direction: TexDirection) -> Result<ExitCode, CliError> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut recursive = false;
    let mut opts = Options::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" | "--output" => {
                output = Some(it.next().ok_or_else(|| usage("-o needs a path"))?.into());
            }
            "-r" | "--recursive" => recursive = true,
            "--raw" => opts.save_raw_dds = true,
            "--gloss" => opts.separate_gloss = true,
            "--delete" => opts.delete_sources = true,
            "--png" => opts.format = convert::ImageFormat::Png,
            s if s.starts_with('-') => {
                return Err(usage(format!("unknown option '{s}'")));
            }
            s => {
                if input.replace(s.into()).is_some() {
                    return Err(usage("only one input is allowed"));
                }
            }
        }
    }
    let input = input.ok_or_else(|| usage("convert needs an input file or folder"))?;
    if !input.exists() {
        return Err(CliError::Runtime(Error::msg(format!(
            "{} does not exist",
            input.display()
        ))));
    }
    if input.is_dir() {
        let run_batch = if direction == TexDirection::Import {
            convert::import_batch
        } else {
            convert::batch
        };
        let results = run_batch(&input, output.as_deref(), &opts, recursive)?;
        let mut failed = 0;
        for (file, r) in &results {
            match r {
                Ok(out) => {
                    if let Some(p) = out.last() {
                        println!("ok    {} -> {}", file.display(), p.display());
                    } else {
                        println!("ok    {} -> ", file.display());
                    }
                }
                Err(e) => {
                    failed += 1;
                    eprintln!("FAIL  {}: {e}", file.display());
                }
            }
        }
        println!("{} converted, {} failed", results.len() - failed, failed);
        return Ok(if failed == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        });
    }
    match output {
        Some(o)
            if o.extension().is_some_and(|e| {
                if direction == TexDirection::Import {
                    e.eq_ignore_ascii_case("dds")
                } else {
                    e.eq_ignore_ascii_case("tif")
                        || e.eq_ignore_ascii_case("tiff")
                        || e.eq_ignore_ascii_case("png")
                }
            }) =>
        {
            opts.output = convert::Output::File(o);
        }
        Some(o) => opts.output = convert::Output::Dir(o),
        None => {}
    }
    let run_one = if direction == TexDirection::Import {
        convert::import
    } else {
        convert::convert
    };
    let result = run_one(&input, &opts);
    match result {
        Ok(out) => {
            for f in out {
                println!("wrote {}", f.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => Err(CliError::from(e)),
    }
}
