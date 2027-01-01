use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    // The Blood package is the parent directory of this host.
    let blood_pkg = manifest.join("../modforge-parse-blood");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let blood = std::env::var("BLOOD_BIN").unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_default();
        format!("{home}/.blood/bin/blood")
    });
    for entry in std::fs::read_dir(&blood_pkg).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "blood") {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    let status = Command::new(&blood)
        .current_dir(&blood_pkg)
        .args(["build", "--release", "--emit", "staticlib", "-o"])
        .arg(out.join("libmodforge_parse.a"))
        .status()
        .expect("run blood build");
    assert!(status.success(), "blood build failed");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=modforge_parse");
    // Blood staticlib host requirements on Linux (glibc >= 2.34
    // folds pthread/dl into libc; -lm for float code).
    println!("cargo:rustc-link-lib=m");
}
