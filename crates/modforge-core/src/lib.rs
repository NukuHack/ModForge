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
//! `ModForge` core library: domain and app logic over the format
//! layer.
//!
//! A desktop toolkit for Kingdom Come: Deliverance II modders — edit game
//! data and localisation, build mods into `.pak` files, manage load order,
//! find mod conflicts, convert textures. File formats, containers and
//! text parsing live in `modforge-parse` and are re-exported here, so
//! `modforge_core::xml`, `::pak`, `::adb`, … keep working; this crate
//! owns the data model, services (load/export), merge, validation,
//! conflicts, loadouts and the other app logic. Presentation lives in
//! the GUI crate. Pure Rust, no OS-specific code outside
//! [`paths::config_dir`], so the same crate builds and runs on
//! Linux/Windows/macOS, x64 and ARM64.

pub mod audio;
pub mod blacksmith_recipe;
pub mod cli;
pub mod conflicts;
pub mod eula;
pub mod export_presets;
pub mod framework_authoring;
pub mod game_process;
pub mod held_kinds;
pub mod hotpak;
pub mod mod_merge;
pub mod model;
pub mod model_compile;
pub mod model_export;
pub mod mods;
pub mod native_mod;
pub mod paths;
pub mod ptf_convert;
pub mod ptf_fix;
pub mod recovery;
pub mod relations;
pub mod row_anchor;
pub mod services;
pub mod single_raw;
pub mod steam;
pub mod texture_refs;
pub mod update;
pub mod user_config;
pub mod validate;

// Format layer facade: every modforge-parse module under its
// historical core path.
pub use modforge_parse::{
    adb, archive, catalog, cfg, crch, data_tables, entities, error, files, formats, image,
    inventory, json_trivia, language, localization, log, lua, lua_api, material, movie, pak, props,
    skin, storm, tbl, tex, util, xml, xsd,
};

pub use error::{Error, Result};
pub use language::Language;
pub use model::{
    Attribute, CarriedEntry, HeldLooseFile, ItemEntry, ModData, ModItem, ModLoadLevel,
};
pub use services::Forge;
