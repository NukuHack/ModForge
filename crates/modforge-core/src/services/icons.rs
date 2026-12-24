use super::items::{
    dup_stem_remap, export_stem, output_file_in, remap_stage_path, sorted_dir_entries,
};
use crate::error::Result;
use crate::model::{Icon, ItemPath, ModData};
use crate::pak::map_entries_parallel;
use crate::util::{os_string, stem_of};
use std::path::Path;

// ── Icons ─────────────────────────────────────────────────────────────────

/// Icon shown for placeholder icon ids (`0` / `replaceme`).
pub const FALLBACK_ICON_ID: &str = "crime_investigation_icon";

/// How many icons to read out of a pak (was a `load_all: bool`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconLoading {
    /// Every UI texture (opt-in via the settings toggle).
    All,
    /// Only the fallback icon; the rest stay on disk.
    FallbackOnly,
}

impl IconLoading {
    #[must_use]
    pub const fn from_bool(load_all: bool) -> IconLoading {
        if load_all {
            IconLoading::All
        } else {
            IconLoading::FallbackOnly
        }
    }
}

#[must_use]
pub fn index_icons_from_pak_mode(pak_path: &Path, loading: IconLoading) -> Vec<Icon> {
    let pak_name = os_string(pak_path.file_name());
    // Skipped icons just don't render; the item load
    // warning covers the pak being unreadable.
    let (icons, _skipped) = map_entries_parallel(
        pak_path,
        |n| {
            crate::util::ends_with_ignore_case(n, ".dds")
                && n.get(.."libs/ui/textures".len())
                    .is_some_and(|p| p.eq_ignore_ascii_case("libs/ui/textures"))
                && (loading == IconLoading::All
                    || stem_of(n).eq_ignore_ascii_case(FALLBACK_ICON_ID))
        },
        |name, data| Icon {
            path: ItemPath::new(Some(&pak_name), name),
            data: data.to_vec(),
        },
    );
    icons
        .into_iter()
        .filter(|e| !stem_of(e.path.inner()).is_empty())
        .collect()
}

#[must_use]
pub fn load_mod_icons_mode(data_dir: &Path, loading: IconLoading) -> Vec<Icon> {
    sorted_dir_entries(data_dir)
        .into_iter()
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("pak"))
        })
        .flat_map(|pak| index_icons_from_pak_mode(&pak, loading))
        .collect()
}

/// Decode an icon by id alone, so list rows never need to clone the
/// whole item just to show its icon.
#[must_use]
pub fn icon_rgba_by_id(
    raw: &str,
    mod_data: &ModData,
    game: &ModData,
) -> Option<crate::tex::codec::Rgba> {
    // Placeholder ids (buffs carry them) fall back to the
    // crime-investigation bunny — deliberate, nukuhack likes it.
    let key: std::borrow::Cow<'_, str> = if raw == "0" || raw.eq_ignore_ascii_case("replaceme") {
        FALLBACK_ICON_ID.into()
    } else {
        crate::util::lowercase_cow(raw)
    };
    let icon = mod_data.get_icon(&key).or_else(|| game.get_icon(&key))?;
    crate::tex::codec::decode_dds(&icon.data).ok()
}

pub(super) fn write_mod_icons(mod_data: &ModData, game_dir: &str) -> Result<()> {
    // Same preserved-dup padding as items (dup02..dup27).
    let remap = dup_stem_remap(
        mod_data
            .items
            .iter()
            .map(|i| export_stem(&i.path, &mod_data.id))
            .chain(
                mod_data
                    .icons()
                    .iter()
                    .map(|i| export_stem(&i.path, &mod_data.id)),
            ),
        &mod_data.id,
        0,
    );
    for icon in mod_data.icons() {
        let out = remap_stage_path(
            &output_file_in(&mod_data.folder_in(game_dir), &icon.path, &mod_data.id),
            &remap,
        );
        // Atomic (tmp+rename): a crash must not leave a truncated
        // icon staged for packing. Creates the parent itself.
        crate::util::write_atomic(&out, &icon.data)?;
    }
    Ok(())
}
