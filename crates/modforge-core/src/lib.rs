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
//! `ModForge` core library: everything except the GUI.
//!
//! A desktop toolkit for Kingdom Come: Deliverance II modders — edit game
//! data and localisation, build mods into `.pak` files, manage load order,
//! find mod conflicts, convert textures. Pure Rust, no OS-specific code
//! outside [`paths::config_dir`], so the same crate builds and runs on
//! Linux/Windows/macOS, x64 and ARM64.

pub mod adb;
pub mod archive;
pub mod audio;
pub mod catalog;
pub mod cfg;
pub mod cli;
pub mod conflicts;
pub mod data_tables;
pub mod entities;
pub mod error;
pub mod export_presets;
pub mod files;
pub mod formats;
pub mod game_process;
pub mod image;
pub mod language;
pub mod localization;
pub mod log;
pub mod lua;
pub mod lua_api;
pub mod material;
pub mod mod_merge;
pub mod model;
pub mod mods;
pub mod pak;
pub mod paths;
pub mod props;
pub mod ptf_fix;
pub mod recovery;
pub mod relations;
pub mod row_anchor;
pub mod services;
pub mod skin;
pub mod steam;
pub mod storm;
pub mod tex;
pub mod update;
pub mod user_config;
pub mod util;
pub mod validate;
pub mod xml;

pub use error::{Error, Result};
pub use language::Language;
pub use model::{Attribute, ItemEntry, ModData, ModItem};
pub use services::Forge;
