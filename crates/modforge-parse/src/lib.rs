#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        reason = "tests may panic"
    )
)]
//! `ModForge` format layer: KCD2 file formats, containers and text.
//!
//! Boundary rule: this crate knows bytes and files — XML, cfg,
//! `.adb`/`.mtl`/STORM and the other typed format parsers, pak and
//! archive containers, textures, Lua/entities/localisation text,
//! plus the foundational helpers they share (`util`, `error`,
//! `props`, `log`, layout `paths`, modid/`mod_order.txt` rules).
//! It must not know app state: no services, merge, validation
//! policy, loadouts or UI. That lives in `modforge-core`, which
//! re-exports every module here so existing `modforge_core::…`
//! paths keep working; new format code belongs here, new domain
//! or app logic belongs in core, presentation in the GUI crate.
//!
//! Pure Rust, no OS-specific code outside [`paths::home_dir`], so
//! the same crate builds and runs on Linux/Windows/macOS, x64 and
//! ARM64.

pub mod adb;
pub mod archive;
pub mod catalog;
pub mod cfg;
pub mod crch;
pub mod data_tables;
pub mod entities;
pub mod error;
pub mod files;
pub mod formats;
pub mod image;
pub mod inventory;
pub mod json_trivia;
pub mod language;
pub mod localization;
pub mod log;
pub mod lua;
pub mod lua_api;
pub mod material;
pub mod mods;
pub mod movie;
pub mod pak;
pub mod paths;
pub mod props;
pub mod skin;
pub mod storm;
pub mod tbl;
pub mod tex;
pub mod util;
pub mod xml;
pub mod xsd;

pub use error::{Error, Result};
pub use language::Language;
