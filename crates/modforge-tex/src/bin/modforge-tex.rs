//! Command-line front end of the ModForge texture library.
//!
//! ```text
//! modforge-tex convert <file.dds | folder> [-o <out file|folder>] [-r] [--raw] [--gloss] [--delete]
//! modforge-tex info <file.dds>
//! ```
use modforge_tex::convert::{self, Options};
use modforge_tex::kcd;
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
modforge-tex - Kingdom Come: Deliverance texture converter

USAGE:
  modforge-tex convert <input> [options]   convert a KCD texture (split .dds + .1..N + .a) to TIFF
  modforge-tex info <file.dds>             show format, size, mip count and companion files
  modforge-tex --version | --help

OPTIONS (convert):
  <input>          a .dds file, or a folder (all .dds inside are converted)
  -o, --output P   output .tif file (single input) or output folder (default: next to the input)
  -r, --recursive  also convert sub-folders (output keeps the folder layout)
      --raw        also write the combined, complete .dds
      --gloss      write the alpha/gloss texture as <name>_alpha.tif instead of merging it
      --delete     delete the source files after a successful conversion
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::from(2)
        }
    }
}

fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        None | Some("-h") | Some("--help") | Some("help") => {
            print!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some("-V") | Some("--version") => {
            println!(
                "modforge-tex {}",
                option_env!("MODFORGE_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
            );
            Ok(ExitCode::SUCCESS)
        }
        Some("info") => info(args.get(1).ok_or("info needs a file")?),
        Some("convert") => convert_cmd(&args[1..]),
        Some(other) => Err(format!("unknown command '{other}' (try --help)")),
    }
}

fn info(path: &str) -> Result<ExitCode, String> {
    let tex = kcd::load(&PathBuf::from(path)).map_err(|e| e.to_string())?;
    let (w, h, _) = tex.color.mip_dimensions(0).map_err(|e| e.to_string())?;
    println!("file:     {path}");
    println!("size:     {w}x{h}");
    println!("mips:     {}", tex.color.header.mip_map_count.unwrap_or(1));
    println!("format:   {:?}", tex.color.get_dxgi_format());
    println!("parts:    {} extra mip file(s)", tex.color_mips.len());
    println!(
        "alpha:    {}",
        if tex.alpha.is_some() {
            "yes (.a companion)"
        } else {
            "no"
        }
    );
    Ok(ExitCode::SUCCESS)
}

fn convert_cmd(args: &[String]) -> Result<ExitCode, String> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut recursive = false;
    let mut opts = Options::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" | "--output" => output = Some(it.next().ok_or("-o needs a path")?.into()),
            "-r" | "--recursive" => recursive = true,
            "--raw" => opts.save_raw_dds = true,
            "--gloss" => opts.separate_gloss = true,
            "--delete" => opts.delete_sources = true,
            s if s.starts_with('-') => return Err(format!("unknown option '{s}'")),
            s => {
                if input.replace(s.into()).is_some() {
                    return Err("only one input is allowed".into());
                }
            }
        }
    }
    let input = input.ok_or("convert needs an input file or folder")?;
    if !input.exists() {
        return Err(format!("{} does not exist", input.display()));
    }
    if input.is_dir() {
        let results = convert::batch(&input, output.as_deref(), &opts, recursive)
            .map_err(|e| e.to_string())?;
        let mut failed = 0;
        for (file, r) in &results {
            match r {
                Ok(out) => println!(
                    "ok    {} -> {}",
                    file.display(),
                    out.last()
                        .map_or(String::new(), |p| p.display().to_string())
                ),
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
                e.eq_ignore_ascii_case("tif") || e.eq_ignore_ascii_case("tiff")
            }) =>
        {
            opts.output_file = Some(o)
        }
        Some(o) => opts.output_dir = Some(o),
        None => {}
    }
    match convert::convert(&input, &opts) {
        Ok(out) => {
            for f in out {
                println!("wrote {}", f.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => Err(e.to_string()),
    }
}
