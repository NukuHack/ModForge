//! `ModForge tex …` — command-line front end of the texture backend,
//! merged into the main binary (formerly the separate modforge-tex tool).
//!
//! ```text
//! ModForge tex convert <file.dds | folder> [-o <out file|folder>] [-r] [--raw] [--gloss] [--delete]
//! ModForge tex info <file.dds>
//! ```
use modforge_core::error::Error;
use modforge_core::tex::convert::Options;
use modforge_core::tex::kcd;
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
ModForge tex - Kingdom Come: Deliverance texture converter

USAGE:
  ModForge tex convert <input> [options]   convert a KCD texture (split .dds + .1..N + .a) to TIFF/PNG/TGA
  ModForge tex import <input> [options]    reverse: PNG/TGA/TIFF/JPEG to a KCD split .dds set
  ModForge tex info <file.dds>             show format, size, mip count and companion files
  ModForge tex --version | --help

OPTIONS (convert):
  <input>          a .dds file, or a folder (all .dds inside are converted)
  -o, --output P   output .tif file (single input) or output folder (default: next to the input)
  -r, --recursive  also convert sub-folders (output keeps the folder layout)
      --png        export PNG instead of TIFF (normals: 16-bit PNG)
      --tga        export TGA instead of TIFF (8-bit; normals lose float precision)
      --raw        convert: also write the combined, complete .dds
                   import: write one combined .dds instead of split parts
      --gloss      convert: write the alpha/gloss texture as <name>_alpha.tif instead of merging it
                   import: read <name>_alpha.tif/png as the alpha companion
      --delete     delete the source files after a successful conversion
";

/// Runtime failures exit 1 (usage errors exit 2 in the core
/// parser, before this runs).
type CliError = Error;

pub fn main_entry(cmd: modforge_core::cli::TexCommand) -> ExitCode {
    match run(cmd) {
        Ok(code) => code,
        Err(msg) => {
            modforge_core::log::LogFile::in_config_dir(&modforge_core::paths::config_dir())
                .error(&msg.to_string());
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

/// Execute a parsed tex command (parsing is core
/// `cli::parse_args`, unit-tested there).
fn run(cmd: modforge_core::cli::TexCommand) -> Result<ExitCode, CliError> {
    use modforge_core::cli::TexCommand;
    match cmd {
        TexCommand::Help => {
            print!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        TexCommand::Version => {
            println!("ModForge {}", modforge_core::update::app_version());
            Ok(ExitCode::SUCCESS)
        }
        TexCommand::Info(path) => info(&path.to_string_lossy()),
        TexCommand::Convert {
            direction,
            input,
            output,
            recursive,
            mut opts,
        } => convert_cmd(direction, &input, output, recursive, &mut opts),
    }
}

fn info(path: &str) -> Result<ExitCode, CliError> {
    let base = PathBuf::from(path);
    let tex = kcd::load(&base)?;
    let (w, h, _) = tex
        .color
        .mip_dimensions(0)
        .map_err(|e| Error::msg(e.to_string()))?;
    // Format detection + set diagnosis from the typed set
    // unit (name + header), the same facts the Textures
    // preview and --validate use.
    let main_bytes = std::fs::read(&base).unwrap_or_default();
    let header = modforge_core::tex::set::parse_header(
        &main_bytes[..main_bytes.len().min(148)],
        main_bytes.len() as u64,
        false,
    );
    let format = header.as_ref().and_then(|h| h.format.as_ref()).map_or_else(
        || format!("{:?}", tex.color.get_dxgi_format()),
        |f| f.label.clone(),
    );
    let mut members: Vec<(String, u64)> = Vec::new();
    let name = base
        .file_name()
        .map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned());
    let size_of = |p: &std::path::Path| std::fs::metadata(p).map_or(0, |m| m.len());
    members.push((name.clone(), size_of(&base)));
    for part in tex.color_mips.iter().chain(&tex.alpha_mips) {
        if let Some(file) = part.file_name() {
            members.push((file.to_string_lossy().into_owned(), size_of(part)));
        }
    }
    let alpha_header = tex.alpha_base.as_ref().and_then(|alpha_path| {
        members.push((format!("{name}.a"), size_of(alpha_path)));
        let bytes = std::fs::read(alpha_path).ok()?;
        Some((bytes, size_of(alpha_path)))
    });
    let (colour, alpha) = modforge_core::tex::set::chains_from_members(
        members.iter().map(|(n, s)| (n.as_str(), *s)),
        Some((
            &main_bytes[..main_bytes.len().min(148)],
            main_bytes.len() as u64,
        )),
        alpha_header
            .as_ref()
            .map(|(bytes, total)| (&bytes[..bytes.len().min(144)], *total)),
    );
    let problems = modforge_core::tex::set::diagnose_set(
        &colour,
        &alpha,
        modforge_core::tex::set::OrphanPolicy::Report,
        &|_, _| false,
    );
    println!(
        "file:     {path}\nsize:     {w}x{h}\nmips:     {}\nformat:   {format}\nparts:    {} extra mip file(s)\nalpha:    {}",
        tex.color.header.mip_map_count.unwrap_or(1),
        tex.color_mips.len(),
        if tex.alpha.is_some() { "yes (.a companion)" } else { "no" }
    );
    if let Some(header) = &header {
        for note in &header.notes {
            println!("note:     {note}");
        }
    }
    for problem in &problems {
        println!("warning:  {problem}");
    }
    Ok(ExitCode::SUCCESS)
}

fn convert_cmd(
    direction: modforge_core::image::KcdDirection,
    input: &std::path::Path,
    output: Option<PathBuf>,
    recursive: bool,
    opts: &mut Options,
) -> Result<ExitCode, CliError> {
    if !input.exists() {
        return Err(Error::msg(format!("{} does not exist", input.display())));
    }
    // One core dispatch; this is only the CLI formatter.
    match modforge_core::tex::run(direction, input, output, opts, recursive)? {
        modforge_core::tex::TexOutcome::Batch(results) => {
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
            Ok(if failed == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            })
        }
        modforge_core::tex::TexOutcome::Single(out) => {
            for f in out {
                println!("wrote {}", f.display());
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}
