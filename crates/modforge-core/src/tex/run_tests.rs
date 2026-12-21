//! Tests for `mod` (split out of `mod.rs` for readability).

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
