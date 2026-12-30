//! Format/layout path helpers: the on-disk and in-pak spellings
//! ModForge reads and writes (case-insensitive child lookup,
//! canonical inner-path casing, staging namespace, localisation
//! pak location). App-level locations (config dir, game/mods
//! folders) stay in `modforge-core::paths`, which re-exports
//! these so existing `paths::` call sites are unchanged.

use crate::language::Language;
use std::path::PathBuf;

pub fn home_dir() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map(PathBuf::from).unwrap_or_default()
}

/// Existing child of `parent` named `name`, matched
/// case-insensitively when the exact name is absent (a mod
/// shipped with `data/` or `localization/` on a case-sensitive
/// filesystem must not grow a second `Data/` beside it).
/// Falls back to `parent/name` when nothing matches, so
/// not-yet-created paths keep their canonical spelling. No
/// on-disk rename is ever implied by this lookup.
#[must_use]
pub fn existing_child_ci(parent: &std::path::Path, name: &str) -> PathBuf {
    let exact = parent.join(name);
    if exact.symlink_metadata().is_ok() {
        return exact;
    }
    if let Ok(rd) = std::fs::read_dir(parent) {
        let mut matches: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
            })
            .collect();
        matches.sort();
        if let Some(found) = matches.into_iter().next() {
            return found;
        }
    }
    exact
}

/// Case-variant child folders of `folder` named `name`
/// (`Data` beside `data` on a case-sensitive filesystem),
/// canonical spelling first, then by path — the one home
/// for the copies in mod load, row anchor and export,
/// whose bool-only sort left the order of the non-canonical
/// variants to read_dir order (load order differed by run).
/// Empty when none exists.
#[must_use]
pub fn child_dirs_ci(folder: &std::path::Path, name: &str) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(folder)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.is_dir() && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name))
                })
                .collect()
        })
        .unwrap_or_default();
    dirs.sort_by(|a, b| {
        let rank = |p: &PathBuf| p.file_name().is_some_and(|n| n != name);
        rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
    });
    dirs
}

/// Whether any case-variant child folder named `name`
/// exists: `!child_dirs_ci(..).is_empty()` without
/// collecting and sorting every match (existence probes
/// in folder scans ran that per child).
#[must_use]
pub fn has_child_dir_ci(folder: &std::path::Path, name: &str) -> bool {
    std::fs::read_dir(folder).is_ok_and(|rd| {
        rd.filter_map(|e| e.ok().map(|e| e.path()))
            .any(|p| p.is_dir() && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)))
    })
}

/// Canonical casing for a pak inner path: known KCD2
/// directory segments get their vanilla spelling
/// (`libs/tables` -> `Libs/Tables`, `libs/ui/textures/icons`
/// -> `Libs/UI/Textures/Icons`), everything else — unknown
/// directories and the file name itself — is verbatim.
/// Lookup everywhere stays case-insensitive; this only
/// decides what ModForge *writes*.
#[must_use]
pub fn canonical_inner_path(inner: &str) -> String {
    // (parent segment, segment) -> canonical, both matched
    // case-insensitively; "" parent = pak root. Context
    // matters: a bare `tables/` folder is not `Libs/Tables`.
    const SEGMENTS: &[(&str, &str, &str)] = &[
        ("", "libs", "Libs"),
        ("", "scripts", "Scripts"),
        ("", "localization", "Localization"),
        ("", "data", "Data"),
        ("", "objects", "Objects"),
        ("", "animations", "Animations"),
        ("", "sounds", "Sounds"),
        ("", "music", "Music"),
        ("", "levels", "Levels"),
        ("data", "libs", "Libs"),
        ("data", "scripts", "Scripts"),
        ("data", "objects", "Objects"),
        ("data", "animations", "Animations"),
        ("data", "sounds", "Sounds"),
        ("data", "music", "Music"),
        ("data", "localization", "Localization"),
        ("libs", "tables", "Tables"),
        ("libs", "ui", "UI"),
        ("libs", "flownodes", "FlowNodes"),
        ("libs", "storm", "Storm"),
        ("ui", "textures", "Textures"),
        ("textures", "icons", "Icons"),
        ("scripts", "mods", "Mods"),
        ("scripts", "entities", "Entities"),
        ("scripts", "quests", "Quests"),
        ("animations", "mannequin", "Mannequin"),
        ("mannequin", "adb", "ADB"),
        ("localization", "dialog", "Dialog"),
    ];
    // Parent identity as the old lowercased-parent compare
    // saw it, without allocating for the ASCII common case.
    // A non-ASCII parent still goes through full Unicode
    // lowercasing (`tur\u{212a}ish` is the Turkish folder:
    // KELVIN SIGN lowercases to `k`), exactly as before.
    const fn parent_is(parent_lower: &str, want: &str) -> bool {
        // `want` is always ASCII, so this is the old
        // `lowercased_parent == want` for ASCII parents and
        // for already-lowercased non-ASCII ones alike.
        parent_lower.eq_ignore_ascii_case(want)
    }
    // One pass, one allocation: segments split on either
    // separator (the old shape replaced `\\`, collected the
    // parts, lowercased every parent and built a Vec<String>
    // to join — ~2 allocations per segment for one result).
    let mut out = String::with_capacity(inner.len() + 8);
    let mut parts = inner.split(['/', '\\']).peekable();
    let mut parent = "";
    let mut first = true;
    while let Some(part) = parts.next() {
        if !first {
            out.push('/');
        }
        first = false;
        // The last segment is the file name: verbatim.
        if parts.peek().is_none() {
            out.push_str(part);
            break;
        }
        let parent_lower: std::borrow::Cow<'_, str> = if parent.is_ascii() {
            std::borrow::Cow::Borrowed(parent)
        } else {
            std::borrow::Cow::Owned(parent.to_lowercase())
        };
        let canonical: Option<std::borrow::Cow<'_, str>> = SEGMENTS
            .iter()
            .find(|(p, lower, _)| parent_is(&parent_lower, p) && part.eq_ignore_ascii_case(lower))
            .map(|(_, _, canonical)| std::borrow::Cow::Borrowed(*canonical))
            .or_else(|| {
                // A localization folder under any parent
                // (`Data/localization/…`, nested copies).
                part.eq_ignore_ascii_case("localization")
                    .then_some(std::borrow::Cow::Borrowed("Localization"))
            })
            .or_else(|| {
                // Localization/<Language>/Dialog and
                // Localization/<Language>_xml/…: the language
                // identity canonicalizes (`english_xml` ->
                // `English_xml`) however it was authored.
                parent_is(&parent_lower, "localization").then(|| {
                    let (stem, suffix) = match part
                        .get(part.len().saturating_sub(4)..)
                        .filter(|tail| tail.eq_ignore_ascii_case("_xml"))
                    {
                        Some(_) => (&part[..part.len() - 4], "_xml"),
                        None => (part, ""),
                    };
                    Language::from_any(stem)
                        .map(|l| std::borrow::Cow::Owned(format!("{}{suffix}", l.pak_stem())))
                })?
            })
            .or_else(|| {
                // Dialog directly under a language folder.
                // ASCII parents borrow the original casing,
                // so the `_xml` strip is case-insensitive
                // (the old parent was fully lowercased).
                let parent_stem = match parent_lower
                    .get(parent_lower.len().saturating_sub(4)..)
                    .filter(|tail| tail.eq_ignore_ascii_case("_xml"))
                {
                    Some(_) => &parent_lower[..parent_lower.len() - 4],
                    None => &parent_lower,
                };
                (part.eq_ignore_ascii_case("dialog")
                    && Language::valid().any(|l| {
                        parent_is(&parent_lower, l.pak_stem())
                            || parent_is(parent_stem, l.pak_stem())
                    }))
                .then_some(std::borrow::Cow::Borrowed("Dialog"))
            });
        out.push_str(canonical.as_deref().unwrap_or(part));
        parent = part;
    }
    out
}

/// Canonical stem for a vanilla pak (`tables` -> `Tables`,
/// `ipl_gamedata` -> `IPL_GameData`); `None` for non-vanilla
/// stems, which keep their own spelling.
#[must_use]
pub fn canonical_pak_stem(stem: &str) -> Option<&'static str> {
    const VANILLA: &[(&str, &str)] = &[
        ("tables", "Tables"),
        ("ipl_gamedata", "IPL_GameData"),
        ("ipl_textures", "IPL_Textures"),
        ("scripts", "Scripts"),
        ("animations", "Animations"),
        ("textures", "Textures"),
        ("sounds", "Sounds"),
        ("shaders", "Shaders"),
        ("music", "Music"),
        // The loose-files pak is lowercase in the wild and in
        // every ModForge export so far; keep it.
        ("data", "data"),
    ];
    VANILLA
        .iter()
        .find(|(lower, _)| stem.eq_ignore_ascii_case(lower))
        .map(|(_, canonical)| *canonical)
}

/// Export staging, Data-relative or pak-inner namespace:
/// `_stage/<pak-stem>/<inner>`. The one home for the staging
/// decision — substring/component copies of it silently
/// dropped shipped files (`Data/x_stage.pak` from backups,
/// `Data/Scripts/_stage/*.lua` from validate/conflicts/
/// export-as/merge) and let `Data/_STAGE/` leak through
/// case-sensitive copies. A `_stage` folder anywhere else
/// (nested under `Scripts/`, under `Localization/`, a Sound
/// Framework pack) is shipped content, not staging.
#[must_use]
pub fn is_stage_inner(inner: &str) -> bool {
    inner
        .get(.."_stage/".len())
        .is_some_and(|p| p.eq_ignore_ascii_case("_stage/"))
}

/// [`is_stage_inner`] for a mod-relative path (`Data/_stage/…`).
#[must_use]
pub fn is_stage_rel(rel: &str) -> bool {
    rel.get(.."data/".len())
        .is_some_and(|p| p.eq_ignore_ascii_case("data/"))
        && is_stage_inner(&rel["data/".len()..])
}
