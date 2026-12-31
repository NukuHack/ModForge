//! Merge provenance report (`merge-provenance.txt`),
//! split out of `mod_merge.rs` (pure move).

use super::{
    dedupe_warnings, mod_label, mod_ref, shown, shown_plain, source_warnings, AdbDeletionKind,
    AdbEntryStatus, AdbFileDiff, Choice, ConflictKey, Language, MergeMeta, MergeOptions, ModData,
    Run,
};
use std::collections::HashMap;

/// One provenance section: title with count, `- none` when
/// empty so the reader knows it was checked, else the lines.
fn provenance_section(out: &mut String, title: &str, lines: &[String]) {
    use std::fmt::Write as _;
    let _ = writeln!(out, "\n{title} ({}):", lines.len());
    if lines.is_empty() {
        let _ = writeln!(out, "  - none");
    }
    for line in lines {
        let _ = writeln!(out, "  - {line}");
    }
}

/// The detailed merge result written to
/// `merge-provenance.txt`: sources with their loaded counts,
/// result totals, every resolved conflict with its
/// candidates and pick, every duplicate-id group and its
/// outcome, every loose file copied/generated with its
/// source, identical loose files deduped, loose-file
/// collision handling, the detailed .adb/XML/Lua entries
/// (picked vs auto-took, real deletions listed, absences
/// counted), and every warning (skipped/dropped entries
/// included). Non-conflicting item/config/text/icon rows
/// are counted, not listed — their origin is the selection
/// list above, and listing thousands would bury the
/// decisions this file exists to audit.
pub(super) fn provenance<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    meta: &MergeMeta,
    options: &MergeOptions,
    choices: &HashMap<ConflictKey, Choice, S>,
    out: &ModData,
    r: &Run,
    base_note: Option<&str>,
) -> String {
    use std::fmt::Write as _;
    let mut text = format!(
        "Merged by ModForge on {} into '{}' ({}).\nSelection order (candidate/load order):\n",
        meta.created, meta.name, meta.id
    );
    for (i, m) in mods.iter().enumerate() {
        let _ = writeln!(
            text,
            "{}. {} ({}) version {} — {} items, {} config, {} text, {} icons loaded; \
             inventory: {}; contributed {} loose file{}",
            i + 1,
            mod_label(m),
            m.id,
            m.mod_version,
            m.items.len(),
            m.config.len(),
            m.localizations
                .values()
                .map(indexmap::IndexMap::len)
                .sum::<usize>(),
            m.icons().len(),
            m.content.summary(),
            r.loose_contributed.get(i).copied().unwrap_or(0),
            if r.loose_contributed.get(i).copied().unwrap_or(0) == 1 {
                ""
            } else {
                "s"
            },
        );
        let packed = r.packed_contributed.get(i).copied().unwrap_or(0);
        if packed > 0 {
            // Append to the source line just written.
            text.pop();
            let _ = writeln!(
                text,
                ", contributed {packed} packed texture{}",
                if packed == 1 { "" } else { "s" }
            );
        }
    }
    if let Some(note) = base_note {
        let _ = writeln!(text, "{note}");
    }
    let _ = writeln!(
        text,
        "Result: {} items, {} config, {} text, {} icons, {} packed textures, {} loose files, {} identical duplicates, {} duplicate ids.",
        r.stats.items,
        r.stats.config,
        r.stats.localization,
        r.stats.icons,
        r.stats.packed,
        r.stats.files,
        r.stats.identical,
        r.stats.duplicate_ids
    );
    {
        let subsets: Vec<String> = [
            (r.stats.scripts, "scripts"),
            (r.stats.adb, "adb"),
            (r.stats.materials, "materials"),
            (r.stats.entities, "entities"),
            (r.stats.audio, "audio"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, label)| format!("{n} {label}"))
        .collect();
        if r.stats.auto_merged_items > 0 || !subsets.is_empty() {
            let _ = writeln!(
                text,
                "Of those: {} auto-merged items; loose files include {}.",
                r.stats.auto_merged_items,
                if subsets.is_empty() {
                    "no scripts/adb/materials/entities/audio".to_owned()
                } else {
                    subsets.join(", ")
                }
            );
        }
    }
    {
        let mut parts: Vec<String> = Vec::new();
        if !meta.version.trim().is_empty() {
            parts.push(format!("version {}", meta.version));
        }
        if !meta.author.trim().is_empty() {
            parts.push(format!("author {}", meta.author));
        }
        if !out.supports_game_versions.is_empty() {
            parts.push(format!(
                "supports game versions: {}",
                out.supports_game_versions.join(", ")
            ));
        }
        if out.modifies_level {
            parts.push("modifies a level".into());
        }
        if !parts.is_empty() {
            let _ = writeln!(text, "Merged mod: {}.", parts.join("; "));
        }
    }
    let _ = writeln!(
        text,
        "Loose-file strategy: {} (per-file picks override; DDS textures are always picked manually).",
        options.loose.name()
    );
    if options.loose_overrides_last {
        let _ = writeln!(
            text,
            "Pak priority: loose overrides load last ON — loose Data files export into \
             Data/zzz_{}_loose.pak instead of data.pak. That a zzz_ pak wins is a \
             lexicographic pak-order inference (Data paks open in filename order, last \
             copy of an inner path wins), unproven in game within a mod, against other \
             mods/mod_order.txt, and for patch tables; single-Data-pak export refuses \
             the combination.",
            meta.id
        );
    }
    if !options.loc_fallback.is_empty() {
        let _ = writeln!(
            text,
            "Localization fallback fill: ON, chain {} ({} key(s) filled; filled text is \
             copied from the chain language, not translated, and whether the game falls \
             back on its own for a missing key is unproven).",
            options
                .loc_fallback
                .iter()
                .map(Language::name)
                .collect::<Vec<_>>()
                .join(" -> "),
            r.stats.loc_filled
        );
    }
    let _ = writeln!(
        text,
        "Original mods were not modified. This file is ignored by the game."
    );

    if !r.bundle_notes.is_empty() {
        provenance_section(&mut text, "Bundle picks", &r.bundle_notes);
    }
    if !options.loc_fallback.is_empty() {
        provenance_section(
            &mut text,
            "Localization fallback-filled keys",
            &r.loc_fallback_notes,
        );
    }
    provenance_section(&mut text, "Conflicts resolved", &r.resolved);
    provenance_section(&mut text, "Duplicate ids", &r.duplicate_notes);
    provenance_section(&mut text, "Packed textures", &r.packed_copies);
    provenance_section(&mut text, "Loose files copied", &r.loose_copies);
    provenance_section(&mut text, "Identical files deduped", &r.identical_loose);
    provenance_section(
        &mut text,
        "Loose-file collisions and generated files",
        &r.loose_notes,
    );

    // Detailed .adb/XML/Lua merges: every differing entry,
    // picked vs auto-took; agreed entries counted, real
    // deletions listed, absences counted (listing ~1k
    // older-base absences would bury the decisions).
    let diffs: Vec<(&str, &AdbFileDiff)> = r
        .adb_diffs
        .iter()
        .map(|d| (".adb smart merge", d))
        .chain(r.xml_diffs.iter().map(|d| ("XML detailed merge", d)))
        .chain(r.lua_diffs.iter().map(|d| ("Lua detailed merge", d)))
        .collect();
    let _ = writeln!(
        text,
        "\nDetailed merges ({} file{}):",
        diffs.len(),
        if diffs.len() == 1 { "" } else { "s" }
    );
    if diffs.is_empty() {
        let _ = writeln!(text, "  - none");
    }
    for (kind, diff) in diffs {
        let absences = diff
            .deletions
            .iter()
            .filter(|d| matches!(d.kind, AdbDeletionKind::Absent { .. }))
            .count();
        let _ = writeln!(
            text,
            "  - {} ({kind}; {}; {} agreed entries not listed{}{})",
            diff.dest,
            if diff.vanilla_found {
                "vanilla copy found"
            } else {
                "no vanilla copy"
            },
            diff.agreed,
            if diff.identical_to_vanilla {
                "; merged result identical to vanilla"
            } else {
                ""
            },
            if absences > 0 {
                format!("; {absences} absence(s) counted, not listed")
            } else {
                String::new()
            }
        );
        for entry in &diff.entries {
            let outcome = match choices.get(&entry.key) {
                Some(Choice::Mod(want)) => format!("picked {}", mod_ref(mods, *want)),
                _ => match entry.status {
                    AdbEntryStatus::AutoTaken(winner) => {
                        format!("auto-took {}", mod_ref(mods, winner))
                    }
                    AdbEntryStatus::Conflict => "unresolved".into(),
                },
            };
            let sides: Vec<String> = entry
                .sides
                .iter()
                .map(|s| {
                    format!(
                        "{}: {} ({})",
                        mod_ref(mods, s.mod_index),
                        shown_plain(&s.summary),
                        s.change.name()
                    )
                })
                .collect();
            let _ = writeln!(
                text,
                "      - {outcome}: {} — {}{}",
                entry.title,
                sides.join("; "),
                match &entry.vanilla {
                    Some(v) => format!("; vanilla: {}", shown_plain(v)),
                    None if diff.vanilla_found => "; vanilla: absent".into(),
                    None => String::new(),
                }
            );
        }
        for deletion in &diff.deletions {
            if let AdbDeletionKind::AttributeRemoved { vanilla_value } = &deletion.kind {
                let _ = writeln!(
                    text,
                    "      - deleted: {} — attribute removed by {} (vanilla value {}); merged result {}",
                    deletion.title,
                    mod_ref(mods, deletion.mod_index),
                    shown(vanilla_value),
                    if deletion.merged_deleted {
                        "deletes it"
                    } else {
                        "keeps it"
                    }
                );
            }
        }
    }

    let mut warnings = r.warnings.clone();
    warnings.extend(source_warnings(mods, r));
    dedupe_warnings(&mut warnings);
    provenance_section(&mut text, "Warnings", &warnings);
    text
}
