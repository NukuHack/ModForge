//! Application services: loading game/mod data, manifest, export pipeline,
//! icons, item checks. Ported from `backend/service/*`.
//!
//! Split by responsibility into submodules; everything public is
//! re-exported here so `crate::services::…` paths are unchanged.

mod checks;
mod export;
mod forge;
mod icons;
mod items;
mod manifest;
mod scan;

pub use modforge_parse::formats::parse_json_lenient;

pub use checks::{check_mod_items, diff_table_rows, load_modified_tables, Finding};
pub use export::{
    export_as_plan, export_as_plan_with_options, export_merged_to_folder,
    export_merged_to_folder_progress, export_mod, export_mod_as, export_mod_full,
    export_mod_full_progress, export_mod_with_options, export_mod_with_options_progress,
    export_plan, export_plan_with_options, loose_pak_stem, merge_output_dest,
    validate_merged_output, ExportOptions, ExportOutcome, ExportPlan, ExportProgressSink,
    FullExportOutcome, MergePrefiles, MergedFolderExport,
};
pub use forge::{mod_name_sort_key, sort_mods_by_name, Forge, GameData};
pub use icons::{
    icon_rgba_by_id, index_icons_from_pak_mode, load_mod_icons_mode, IconLoading, FALLBACK_ICON_ID,
};
pub use items::{
    deep_copy_item, item_from_xml_text, item_to_xml_text, items_from_xml_text, load_items,
    load_items_counted, load_pak_items_counted, read_items_from_xml, write_mod_items,
    ItemTextError, ItemTextParse, ItemsTextParse,
};
pub(crate) use items::{storm_patch_suffix, template_rows_warning};
pub(crate) use manifest::collect_carried_from_paks;
pub use manifest::{
    collect_held_loose, format_bytes, large_loose_warning, large_pak_warning, load_mod,
    load_mod_checked, load_mod_manifest, load_mod_metadata, load_mod_with_icon_loading,
    manifest_from_xml_text, manifest_lossy_warnings, manifest_unknowns_equal, parse_manifest,
    render_manifest, write_manifest, LargeModLoad, ManifestTextParse, TooLargeMod, HUGE_MOD_BYTES,
    LARGE_PAK_BYTES,
};
pub use scan::{
    audit_all_paks, audit_report_json, audit_report_text, scan_all_paks, scan_snapshot_json,
    scan_snapshot_new_failures, AuditCategory, AuditFinding, AuditReport, PakScanFailure,
    PakScanReport, PakScanTotals, ScanFailureReason, ScanKind,
};

#[cfg(test)]
mod tests;
