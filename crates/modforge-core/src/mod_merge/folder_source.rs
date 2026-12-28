//! Folder-source merge: merge a folder of unzipped mods
//! (`Source/<mod>/Data|Localization`) without installing
//! them into the game's `Mods/` first.
//!
//! The scan is read-only and explicit (the user picks the
//! folder and presses Scan; nothing autoloads): every child
//! of the source folder is either a merge candidate or a
//! skipped entry with a reason — never silent. Candidates
//! load metadata-only exactly like the installed-mods scan
//! ([`crate::services::load_mod_metadata`]), and the merge
//! itself is the ordinary mod merge over
//! [`super::MergeSource`]s rooted at each candidate's own
//! folder, so loose files and pak entries come from the
//! source folder even when a mod with the same id is
//! installed. Nothing outside the source folder is read
//! (symlinked children are skipped, not followed) and the
//! originals are never written.

use crate::error::{Error, Result};
use crate::model::ModData;
use crate::paths::{existing_child_ci, has_child_dir_ci};
use std::path::{Path, PathBuf};

/// One child of the source folder that is not a merge
/// candidate, with why. Listed in the GUI so a folder the
/// user expected to merge never vanishes silently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedFolder {
    /// Child name (folder or file) inside the source root.
    pub name: String,
    pub reason: String,
}

/// Result of scanning one source folder: the merge
/// candidates (metadata-loaded, folder-name order) and
/// every skipped child with its reason.
#[derive(Debug, Clone)]
pub struct FolderSourceScan {
    pub root: PathBuf,
    /// Exclude masks the scan ran with (trimmed, non-empty),
    /// so the GUI can tell a stale scan from the mask text.
    pub masks: Vec<String>,
    pub mods: Vec<ModData>,
    pub skipped: Vec<SkippedFolder>,
}

/// Wildcard match for exclude masks: `*` matches any run
/// of characters (including none), `?` exactly one.
/// Case-insensitive, because folder names are on
/// Windows/macOS and a mask written there must mean the
/// same here. Matches the whole name, not a substring.
#[must_use]
pub fn mask_matches(mask: &str, name: &str) -> bool {
    let mask: Vec<char> = mask.chars().flat_map(char::to_lowercase).collect();
    let name: Vec<char> = name.chars().flat_map(char::to_lowercase).collect();
    mask_matches_lowered(&mask, &name)
}

/// [`mask_matches`] on pre-lowered char slices: a scan
/// lowers each mask and each child name once instead of
/// re-lowering both for every mask × child pair.
fn mask_matches_lowered(mask: &[char], name: &[char]) -> bool {
    // Classic two-pointer glob with star backtracking:
    // linear-ish, no recursion, no exponential blowup on
    // adversarial masks like `*a*a*a*b`.
    let (mut m, mut n) = (0usize, 0usize);
    let (mut star, mut star_name) = (None, 0usize);
    while n < name.len() {
        if m < mask.len() && (mask[m] == '?' || mask[m] == name[n]) {
            m += 1;
            n += 1;
        } else if m < mask.len() && mask[m] == '*' {
            star = Some(m);
            star_name = n;
            m += 1;
        } else if let Some(s) = star {
            m = s + 1;
            star_name += 1;
            n = star_name;
        } else {
            return false;
        }
    }
    mask[m..].iter().all(|&c| c == '*')
}

/// The masks in GUI mask text, borrowed: comma,
/// semicolon or newline separated, trimmed, empties
/// dropped. One home for the splitting so the
/// allocation-free comparison below cannot drift from
/// [`parse_masks`].
fn mask_parts(text: &str) -> impl Iterator<Item = &str> {
    text.split([',', ';', '\n'])
        .map(str::trim)
        .filter(|mask| !mask.is_empty())
}

/// Split the GUI's mask text into masks (see
/// [`mask_parts`]).
#[must_use]
pub fn parse_masks(text: &str) -> Vec<String> {
    mask_parts(text).map(str::to_owned).collect()
}

/// Whether `masks` is exactly what [`parse_masks`] makes
/// of `text`, without allocating: the merge page asks
/// per frame whether the mask field still matches the
/// last scan.
#[must_use]
pub fn masks_match_text(masks: &[String], text: &str) -> bool {
    mask_parts(text).eq(masks.iter().map(String::as_str))
}

/// Does `dir` look like a mod folder at all: a manifest,
/// or a `Data/`/`Localization/` tree (manifest-less mods
/// load under their folder name, as in the installed
/// scan — warn-don't-block, the load warnings say so).
fn looks_like_mod(dir: &Path) -> bool {
    existing_child_ci(dir, "mod.manifest").is_file()
        || has_child_dir_ci(dir, "Data")
        || has_child_dir_ci(dir, "Localization")
}

/// A skipped folder that itself contains mod folders one
/// level down: the user probably picked one level too
/// high (or the download nested the mod). Naming the
/// shape beats a bare "not a mod".
fn contains_nested_mods(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| {
        rd.filter_map(std::result::Result::ok).any(|entry| {
            let path = entry.path();
            entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
                && looks_like_mod(&path)
        })
    })
}

/// Scan `root` for unzipped mod folders, excluding names
/// matching any of `masks`. Read-only: nothing in or
/// outside the source folder is written, and symlinked
/// children are skipped rather than followed, so the scan
/// never reads outside the source. The root itself is the
/// user's explicit pick and may be a symlink.
///
/// Validation mirrors install staging
/// (`archive::install_archive`): a folder name that is
/// unsafe as a path component (the `safe_join` rules:
/// `:`/trailing dot or space/reserved device name) is
/// skipped, and two folders declaring the same modid
/// (case-insensitively — they would be one folder on
/// Windows/macOS) keep the first in folder order and skip
/// the rest with the kept folder named, like the
/// installed-mods scan.
pub fn scan_folder_source(root: &Path, masks: &[String]) -> Result<FolderSourceScan> {
    let masks: Vec<String> = masks
        .iter()
        .map(|mask| mask.trim().to_owned())
        .filter(|mask| !mask.is_empty())
        .collect();
    if !root.is_dir() {
        return Err(Error::msg(format!(
            "merge source {} is not a folder — pick the folder that contains the unzipped mod folders",
            root.display()
        )));
    }
    // Deterministic folder order (case-insensitive, then
    // exact): duplicate-modid resolution and the default
    // merge order must not depend on read_dir order. The
    // name and its lowercase are computed once per child
    // (the sort comparator used to recompute both, with
    // allocations, per comparison).
    let mut children: Vec<(String, String, PathBuf)> = std::fs::read_dir(root)
        .map_err(|e| {
            Error::msg(format!(
                "merge source {} could not be read: {e}",
                root.display()
            ))
        })?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .map(|child| {
            let name = child_name(&child);
            let lower = name.to_lowercase();
            (lower, name, child)
        })
        .collect();
    children.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    // Masks lowered once for the whole scan.
    let lowered_masks: Vec<Vec<char>> = masks
        .iter()
        .map(|mask| mask.chars().flat_map(char::to_lowercase).collect())
        .collect();

    let mut mods: Vec<ModData> = Vec::new();
    let mut skipped: Vec<SkippedFolder> = Vec::new();
    for (_, name, child) in children {
        let mut skip = |reason: String| {
            skipped.push(SkippedFolder {
                name: name.clone(),
                reason,
            });
        };
        let lowered_name: Vec<char> = name.chars().flat_map(char::to_lowercase).collect();
        if let Some(mask) = masks
            .iter()
            .zip(&lowered_masks)
            .find(|(_, lowered)| mask_matches_lowered(lowered, &lowered_name))
            .map(|(mask, _)| mask)
        {
            skip(format!("excluded by mask {mask:?}"));
            continue;
        }
        let Ok(meta) = child.symlink_metadata() else {
            skip("could not be read".into());
            continue;
        };
        if meta.file_type().is_symlink() {
            skip("symlink — not followed, so nothing outside the source folder is read".into());
            continue;
        }
        if !meta.is_dir() {
            skip(if crate::util::ends_with_ignore_case(&name, ".pak") {
                "a .pak file, not a mod folder — Merge paks handles loose paks".into()
            } else {
                "not a folder (unzip mod archives first)".into()
            });
            continue;
        }
        // Install-staging name safety: a folder that could
        // not be placed into Mods/ under its own name is
        // not merged under it either.
        if crate::pak::safe_join(root, &name).is_none() {
            skip(
                "unsafe folder name (contains ':' or ends with a dot/space, or is a reserved device name)"
                    .into(),
            );
            continue;
        }
        if !looks_like_mod(&child) {
            skip(if contains_nested_mods(&child) {
                "no mod.manifest and no Data/Localization here, but it contains mod folders — scan this folder as the source instead".into()
            } else {
                "no mod.manifest and no Data/Localization — not a mod folder".into()
            });
            continue;
        }
        let mod_data = crate::services::load_mod_metadata(&child);
        if let Some(kept) = mods
            .iter()
            .find(|m| m.id.eq_ignore_ascii_case(&mod_data.id))
        {
            let kept_folder = kept
                .source_folder
                .as_deref()
                .map_or_else(|| kept.id.clone(), child_name);
            skip(format!(
                "duplicate modid {:?} — folder {kept_folder:?} already provides it and wins; rename one modid to merge both",
                mod_data.id
            ));
            continue;
        }
        mods.push(mod_data);
    }
    if mods.is_empty() && looks_like_mod(root) {
        // The user picked one mod folder instead of the
        // folder containing mod folders: say so instead of
        // a bare empty candidate list.
        skipped.push(SkippedFolder {
            name: child_name(root),
            reason: "the source folder itself is a mod folder — pick its parent folder to merge it with its neighbours".into(),
        });
    }
    Ok(FolderSourceScan {
        root: root.to_path_buf(),
        masks,
        mods,
        skipped,
    })
}

fn child_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// Why a chosen merge output folder must not be used for
/// a folder-source merge, if it must not: writing the
/// bundle inside one of the source mod folders would
/// modify an original. Beside the sources (the source
/// root itself, or anywhere else) is fine — the existing
/// destination checks (absent-or-empty, outside the game)
/// still apply on top of this.
#[must_use]
pub fn folder_output_problem(
    source_folders: &[PathBuf],
    output_root: &Path,
    mod_id: &str,
) -> Option<String> {
    let dest = output_root.join(mod_id);
    source_folders
        .iter()
        .find(|folder| crate::paths::path_is_within(&dest, folder))
        .map(|folder| {
            format!(
                "merge output {} is inside source mod folder {} — that would modify an original; pick an output folder outside the source mods",
                dest.display(),
                folder.display()
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_match_whole_name_case_insensitively() {
        assert!(mask_matches("_*", "_backup"));
        assert!(mask_matches("_*", "_"));
        assert!(!mask_matches("_*", "backup"));
        assert!(mask_matches(".*", ".hidden"));
        assert!(mask_matches("*.old", "Cool_Mod.OLD"));
        assert!(mask_matches("mod_?", "mod_1"));
        assert!(!mask_matches("mod_?", "mod_12"));
        assert!(mask_matches("*", "anything"));
        assert!(mask_matches("a*c", "abbbc"));
        assert!(!mask_matches("a*c", "abbbd"));
        assert!(!mask_matches("*a*a*a*b", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
        assert_eq!(parse_masks(" _*, .* ; *.old\n"), ["_*", ".*", "*.old"]);
        assert!(parse_masks(" , ; ").is_empty());
        assert!(masks_match_text(&parse_masks("_*, .*"), " _* ; .*\n"));
        assert!(!masks_match_text(&parse_masks("_*"), "_*, .*"));
        assert!(masks_match_text(&[], " , ; "));
    }

    fn write_mod(root: &Path, folder: &str, modid: &str) {
        let dir = root.join(folder);
        std::fs::create_dir_all(dir.join("Data/Scripts")).unwrap();
        std::fs::write(
            dir.join("mod.manifest"),
            format!("<kcd_mod><info><name>{folder}</name><modid>{modid}</modid></info></kcd_mod>"),
        )
        .unwrap();
        std::fs::write(dir.join("Data/Scripts/x.lua"), format!("-- {modid}")).unwrap();
    }

    #[test]
    fn scan_candidates_and_skipped_with_reasons() {
        let dir = crate::util::temp_dir("folder-source-scan");
        let root = dir.join("downloads");
        std::fs::create_dir_all(&root).unwrap();
        write_mod(&root, "cool_mod", "cool_mod");
        // Folder name != modid resolves by manifest.
        write_mod(&root, "Bacchus", "bacchus");
        // Manifest-less but has Data/: candidate under folder name.
        std::fs::create_dir_all(root.join("loose_only/Data")).unwrap();
        std::fs::write(root.join("loose_only/Data/y.lua"), "-- y").unwrap();
        // Duplicate modid: first in folder order wins.
        write_mod(&root, "aaa_dup", "dup_mod");
        write_mod(&root, "zzz_dup", "dup_mod");
        // Excluded by mask, not-a-mod, nested, file, unsafe name.
        write_mod(&root, "_backup", "backup_mod");
        std::fs::create_dir_all(root.join("screenshots")).unwrap();
        write_mod(&root.join("bundle"), "inner_mod", "inner_mod");
        std::fs::write(root.join("cool_mod.zip"), "zip").unwrap();
        // ':' is illegal in Windows folder names, so this fixture can
        // only exist on unix; the scan check itself stays for folders
        // created on other filesystems.
        #[cfg(unix)]
        {
            std::fs::create_dir_all(root.join("bad:name")).unwrap();
            std::fs::write(root.join("bad:name/mod.manifest"), "<kcd_mod/>").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("cool_mod"), root.join("linked_mod")).unwrap();

        let scan = scan_folder_source(&root, &parse_masks("_*, .*")).unwrap();
        let ids: Vec<&str> = scan.mods.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["dup_mod", "bacchus", "cool_mod", "loose_only"]);
        assert!(
            scan.mods.iter().all(|m| m
                .source_folder
                .as_deref()
                .is_some_and(|f| f.starts_with(&root))),
            "candidates root at their source folders"
        );
        let skipped: Vec<(&str, &str)> = scan
            .skipped
            .iter()
            .map(|s| (s.name.as_str(), s.reason.as_str()))
            .collect();
        let reason = |name: &str| {
            skipped
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, r)| *r)
                .unwrap_or_else(|| panic!("{name} skipped with a reason: {skipped:?}"))
        };
        assert!(
            reason("_backup").contains("excluded by mask"),
            "{skipped:?}"
        );
        assert!(reason("zzz_dup").contains("duplicate modid"), "{skipped:?}");
        assert!(reason("zzz_dup").contains("aaa_dup"), "kept folder named");
        assert!(reason("screenshots").contains("not a mod folder"));
        assert!(reason("bundle").contains("contains mod folders"));
        assert!(reason("cool_mod.zip").contains("not a folder"));
        #[cfg(unix)]
        assert!(reason("bad:name").contains("unsafe folder name"));
        #[cfg(unix)]
        assert!(reason("linked_mod").contains("symlink"));
        // Nothing was written into the source.
        assert!(!root.join("cool_mod/Data/_stage").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_of_a_mod_folder_itself_says_pick_the_parent() {
        let dir = crate::util::temp_dir("folder-source-self");
        write_mod(&dir, "cool_mod", "cool_mod");
        let scan = scan_folder_source(&dir.join("cool_mod"), &[]).unwrap();
        assert!(scan.mods.is_empty());
        assert!(
            scan.skipped
                .iter()
                .any(|s| s.reason.contains("itself is a mod folder")),
            "{:?}",
            scan.skipped
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_missing_root_is_an_error_not_empty() {
        let err = scan_folder_source(Path::new("/nonexistent-modforge-source"), &[])
            .unwrap_err()
            .to_string();
        assert!(err.contains("not a folder"), "{err}");
    }

    #[test]
    fn folder_merge_reads_source_not_installed_same_id() {
        use crate::mod_merge::{
            build_folder_mods, plan_folder_mods, Choice, LooseStrategy, MergeMeta,
        };
        let dir = crate::util::temp_dir("folder-source-merge");
        let game = dir.join("game");
        // An installed mod with the same id and different
        // loose content: the folder merge must not read it.
        let installed = game.join("Mods/cool_mod/Data/Scripts");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("x.lua"), "-- installed").unwrap();
        let root = dir.join("downloads");
        write_mod(&root, "cool_mod", "cool_mod");
        write_mod(&root, "other_mod", "other_mod");
        std::fs::write(root.join("other_mod/Data/Scripts/only.lua"), "-- only").unwrap();

        let scan = scan_folder_source(&root, &[]).unwrap();
        assert_eq!(scan.mods.len(), 2);
        let refs: Vec<&ModData> = scan.mods.iter().collect();
        let game_dir = game.to_string_lossy().into_owned();
        let plan = plan_folder_mods(&refs, &game_dir, LooseStrategy::Manual);
        assert_eq!(plan.conflicts.len(), 1, "{:?}", plan.conflicts);
        let mut choices = std::collections::HashMap::new();
        choices.insert(plan.conflicts[0].key.clone(), Choice::Mod(0));
        let meta = MergeMeta {
            id: "merged".into(),
            name: "Merged".into(),
            description: String::new(),
            author: "me".into(),
            version: "1.0".into(),
            created: "2026".into(),
        };
        let out =
            build_folder_mods(&refs, &game_dir, &choices, LooseStrategy::Manual, &meta).unwrap();
        let x = out
            .copies
            .iter()
            .find(|c| c.dest.ends_with("Scripts/x.lua"))
            .expect("x.lua merged");
        assert_eq!(
            x.held_bytes(),
            Some(b"-- cool_mod".as_slice()),
            "source copy wins the pick, installed copy never read"
        );
        assert!(
            out.copies
                .iter()
                .any(|c| c.dest.ends_with("Scripts/only.lua")),
            "unique loose file carried"
        );
        assert!(
            out.provenance
                .contains("downloads/cool_mod/Data/Scripts/x.lua"),
            "provenance roots at the source folder name:\n{}",
            out.provenance
        );
        assert!(
            !out.provenance.contains(&dir.to_string_lossy().into_owned()),
            "no absolute local paths in provenance"
        );
        assert!(out.provenance.contains("folder-source merge"));
        // Originals untouched, nothing installed.
        assert_eq!(
            std::fs::read_to_string(root.join("cool_mod/Data/Scripts/x.lua")).unwrap(),
            "-- cool_mod"
        );
        assert!(!game.join("Mods/merged").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn output_inside_a_source_mod_is_refused_beside_is_fine() {
        let dir = crate::util::temp_dir("folder-source-output");
        let root = dir.join("downloads");
        write_mod(&root, "cool_mod", "cool_mod");
        let sources = vec![root.join("cool_mod")];
        assert!(
            folder_output_problem(&sources, &root.join("cool_mod"), "merged").is_some(),
            "inside the source mod"
        );
        assert!(
            folder_output_problem(&sources, &root, "merged").is_none(),
            "beside the sources"
        );
        assert!(folder_output_problem(&sources, &dir.join("elsewhere"), "merged").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
