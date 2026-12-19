#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests may panic"
)]
//! `ModForge tex …` CLI (merged from the former modforge-tex binary).
use modforge_core::tex::codec::{encode_dds, Target};
use std::fs;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("mftexcli-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn gradient(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let mut v = Vec::new();
    for y in 0..h {
        for x in 0..w {
            v.extend_from_slice(&f(x, y));
        }
    }
    v
}

#[test]
fn cli_converts_reports_and_sets_exit_codes() {
    let exe = env!("CARGO_BIN_EXE_ModForge");
    let dir = tmp("cli");
    let rgba = gradient(16, 16, |x, _| [(x * 16) as u8, 1, 2, 255]);
    fs::write(
        dir.join("a_dif.dds"),
        encode_dds(&rgba, 16, 16, Target::Bc1, true).unwrap(),
    )
    .unwrap();
    let ok = std::process::Command::new(exe)
        .args([
            "tex",
            "convert",
            dir.join("a_dif.dds").to_str().unwrap(),
            "-o",
            dir.join("x.tif").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert!(dir.join("x.tif").exists());
    let info = std::process::Command::new(exe)
        .args(["tex", "info", dir.join("a_dif.dds").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&info.stdout).contains("size:     16x16"));
    let bad = std::process::Command::new(exe)
        .args(["tex", "convert", dir.join("missing.dds").to_str().unwrap()])
        .output()
        .unwrap();
    // Missing input is a runtime failure (1), not usage (2).
    assert_eq!(bad.status.code(), Some(1));
    let ver = std::process::Command::new(exe)
        .args(["tex", "--version"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&ver.stdout).starts_with("ModForge "));
    for args in [
        vec!["tex", "--version", "junk"],
        vec!["tex", "--help", "junk"],
        vec!["tex", "info", "a.dds", "junk"],
        vec!["tex", "bogus"],
        vec!["tex", "convert", "--bogus"],
        vec!["tex", "convert"],
        vec!["tex", "info"],
    ] {
        let out = std::process::Command::new(exe)
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}
