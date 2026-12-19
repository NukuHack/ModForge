//! Texture backend (formerly the separate modforge-tex crate).
//!
//! * [`kcd`]     – Kingdom Come split-DDS loader (`x.dds`, `x.dds.1..N`, `x.dds.a`, `x.dds.1a..`)
//! * [`convert`] – KCD texture -> TIFF / raw DDS pipeline (port of `KCDTextureExporter`)
//! * [`codec`]   – plain DDS decode / encode helpers (icons, imports)
//!
//! All `BCn` work is delegated to `rusty_dds`; nothing in here implements a codec.

pub mod codec;
pub mod convert;
pub mod kcd;

use std::fmt;

#[derive(Debug)]
pub enum TexError {
    Io(std::io::Error),
    Dds(rusty_dds::Error),
    Tiff(tiff::TiffError),
    Msg(std::borrow::Cow<'static, str>),
}

pub type Result<T> = std::result::Result<T, TexError>;

impl TexError {
    pub fn msg(s: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        TexError::Msg(s.into())
    }
}

impl fmt::Display for TexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TexError::Io(e) => write!(f, "I/O error: {e}"),
            TexError::Dds(e) => write!(f, "DDS error: {e}"),
            TexError::Tiff(e) => write!(f, "TIFF error: {e}"),
            TexError::Msg(m) => f.write_str(m),
        }
    }
}
impl std::error::Error for TexError {}
macro_rules! from_error {
    ($($ty:ty => $variant:ident),+ $(,)?) => {$(
        impl From<$ty> for TexError {
            fn from(e: $ty) -> Self {
                TexError::$variant(e)
            }
        }
    )+};
}
from_error!(std::io::Error => Io, rusty_dds::Error => Dds, tiff::TiffError => Tiff);

/// One texture conversion, file or folder, either direction —
/// the single dispatch the GUI page and the `tex` CLI both
/// format (they used to each re-derive dir-vs-file, the
/// output file-vs-folder extension rule, and the direction
/// match, with two direction enums).
#[derive(Debug)]
pub enum TexOutcome {
    Single(Vec<std::path::PathBuf>),
    Batch(Vec<(std::path::PathBuf, Result<Vec<std::path::PathBuf>>)>),
}

/// Run `direction` on `input`: a folder converts in batch
/// (`output` is the output folder, `None` = beside the input;
/// `recursive` descends), a file converts singly (`output`
/// with a direction-appropriate extension — `.dds` importing,
/// `.tif`/`.tiff`/`.png` exporting — is the output file, any
/// other `output` is its folder, `None` = beside the input).
/// `opts.output` is overwritten for single files; batch
/// ignores it. A missing input is an error, never empty success.
pub fn run(
    direction: crate::image::KcdDirection,
    input: &std::path::Path,
    output: Option<std::path::PathBuf>,
    opts: &mut convert::Options,
    recursive: bool,
) -> Result<TexOutcome> {
    use crate::image::KcdDirection;
    if input.is_dir() {
        let results = match direction {
            KcdDirection::Importer => {
                convert::import_batch(input, output.as_deref(), opts, recursive)?
            }
            KcdDirection::Exporter => convert::batch(input, output.as_deref(), opts, recursive)?,
        };
        return Ok(TexOutcome::Batch(results));
    }
    if !input.is_file() {
        return Err(TexError::msg(format!(
            "Input path is not a file or a directory: {}",
            input.display()
        )));
    }
    opts.output = match output {
        Some(out)
            if out.extension().is_some_and(|e| match direction {
                KcdDirection::Importer => e.eq_ignore_ascii_case("dds"),
                KcdDirection::Exporter => {
                    e.eq_ignore_ascii_case("tif")
                        || e.eq_ignore_ascii_case("tiff")
                        || e.eq_ignore_ascii_case("png")
                }
            }) =>
        {
            convert::Output::File(out)
        }
        Some(out) => convert::Output::Dir(out),
        None => convert::Output::BesideInput,
    };
    let written = match direction {
        KcdDirection::Importer => convert::import(input, opts)?,
        KcdDirection::Exporter => convert::convert(input, opts)?,
    };
    Ok(TexOutcome::Single(written))
}

#[cfg(test)]
mod run_tests {
    use super::run;
    use crate::image::KcdDirection;
    use crate::tex::convert::Options;

    #[test]
    fn missing_input_is_an_error() {
        let mut opts = Options::default();
        let err = run(
            KcdDirection::Exporter,
            std::path::Path::new("/no/such/texture.dds"),
            None,
            &mut opts,
            false,
        )
        .expect_err("missing input");
        assert!(
            err.to_string().contains("not a file or a directory"),
            "{err}"
        );
    }

    #[test]
    fn folder_dispatches_to_batch() {
        let dir = crate::util::temp_dir("tex-run-batch");
        // Empty folder: batch runs and reports no inputs,
        // proving dir-vs-file dispatch without a real texture.
        let mut opts = Options::default();
        let err = run(KcdDirection::Exporter, &dir, None, &mut opts, false)
            .expect_err("no dds in empty folder");
        assert!(err.to_string().contains("No .dds files found"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
