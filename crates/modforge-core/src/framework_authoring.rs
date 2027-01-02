//! KCD2Tools framework *authoring* validation/scaffolding.
//!
//! The Sound and Animation Frameworks are native runtimes
//! ModForge links out to (see `validate::Framework`); what
//! authors ship against them is data — Sound pack INIs
//! under `SoundFramework/`, Animation patch files
//! (`<database>__<modid>.adb`, `clipswaps__<modid>.xml`,
//! `<stem>_controllerdefs__<modid>.xml`) — and that data
//! is checkable here. Rules follow the upstream author
//! docs as reviewed 2026-12-30 (Sound Framework v1.5.0,
//! Animation Framework v1.2.0; [`DOCS_TRACKED`]). Only
//! provable shapes are judged: unknown keys/sections are
//! named warnings (upstream is still moving), never
//! errors, and anything another mod or the base game may
//! provide (moods, speaker keys, recordings) warns as
//! "not in this mod", not "broken".

use crate::adb::{
    AnimDb, AnimDbSection, Fragment, FragmentBlend, FragmentBlendList, FragmentGroup,
    FragmentGroupChild, FragmentList, SubAdbs,
};
use crate::error::{Error, Result};
use crate::native_mod::parse_ini;
use crate::util::ends_with_ignore_case;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Upstream docs this validation was written against.
/// Bump (and re-read the MODDING guides) when upstream
/// releases; the GUIDE tracks the same versions.
pub const DOCS_TRACKED: &str =
    "KCD2Tools Sound Framework v1.5.0 + Animation Framework v1.2.0 (docs reviewed 2026-12-30)";

/// Default moods the Sound Framework ships
/// (`KCD2_SoundFramework_moods.ini`).
pub const DEFAULT_MOODS: &[&str] = &[
    "angry",
    "happy",
    "crying",
    "sad",
    "scared",
    "surprised",
    "disgusted",
    "smug",
    "pain",
    "worried",
    "tired",
];

const BUS_ALIASES: &[&str] = &[
    "world",
    "world_loud",
    "player",
    "voice",
    "barks",
    "ambience",
    "world_music",
    "music",
];

/// One authored file to check: shipped path (loose
/// mod-relative or pak inner), origin label, bytes.
#[derive(Debug, Clone)]
pub struct AuthoredFile {
    pub path: String,
    pub origin: String,
    pub bytes: Vec<u8>,
}

/// Cross-file context the checks resolve references
/// against: every shipped path (loose rel + pak inner,
/// lowercased, `/`), localisation keys the mod defines,
/// and voice recording paths (`<lang>/dialog/...ogg`
/// lowercased, from voice paks and loose trees).
#[derive(Debug, Default, Clone)]
pub struct AuthoringContext {
    pub shipped: BTreeSet<String>,
    pub defined_keys: BTreeSet<String>,
    pub voice_recordings: BTreeSet<String>,
    pub mod_id: Option<String>,
}

/// One named problem in one authored file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthoringProblem {
    pub path: String,
    pub origin: String,
    pub detail: String,
    pub animation: bool,
}

fn problem(file: &AuthoredFile, animation: bool, detail: impl Into<String>) -> AuthoringProblem {
    AuthoringProblem {
        path: file.path.clone(),
        origin: file.origin.clone(),
        detail: detail.into(),
        animation,
    }
}

/// Is this shipped path a framework-authored file whose
/// *content* validation reads (not just its shape)?
#[must_use]
pub fn is_authored_path(rel: &str) -> bool {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    (ends_with_ignore_case(file, ".ini")
        && rel
            .split('/')
            .any(|p| p.eq_ignore_ascii_case("SoundFramework")))
        || (ends_with_ignore_case(file, ".xml")
            && (file
                .get(.."clipswaps__".len())
                .is_some_and(|p| p.eq_ignore_ascii_case("clipswaps__"))
                || crate::util::contains_ignore_case(file, "_controllerdefs__")))
        || (ends_with_ignore_case(file, ".adb")
            && file
                .rsplit_once('.')
                .map_or(file, |(stem, _)| stem)
                .rsplit_once("__")
                .is_some_and(|(base, suffix)| !base.is_empty() && !suffix.is_empty()))
}

/// Check every authored file; problems sorted by
/// path/detail for deterministic reports.
#[must_use]
pub fn check_authored(files: &[AuthoredFile], ctx: &AuthoringContext) -> Vec<AuthoringProblem> {
    // Moods defined by any pack in this mod resolve Mood=.
    let mut moods: BTreeSet<String> = DEFAULT_MOODS
        .iter()
        .map(|m| m.to_ascii_lowercase())
        .collect();
    for file in files {
        if ends_with_ignore_case(&file.path, ".ini") {
            for entry in parse_ini(&String::from_utf8_lossy(&file.bytes)) {
                if entry.key.eq_ignore_ascii_case("Poses") {
                    moods.insert(entry.section.to_ascii_lowercase());
                }
            }
        }
    }
    let mut out = Vec::new();
    for file in files {
        let name = file.path.rsplit('/').next().unwrap_or(&file.path);
        if ends_with_ignore_case(name, ".ini") {
            check_sound_pack(file, ctx, &moods, &mut out);
        } else if name
            .get(.."clipswaps__".len())
            .is_some_and(|p| p.eq_ignore_ascii_case("clipswaps__"))
        {
            check_clipswaps(file, ctx, &mut out);
            check_patch_suffix(file, ctx, &mut out);
        } else if crate::util::contains_ignore_case(name, "_controllerdefs__") {
            check_controllerdefs(file, &mut out);
            check_patch_suffix(file, ctx, &mut out);
        } else if ends_with_ignore_case(name, ".adb") {
            check_adb_patch(file, &mut out);
            check_patch_suffix(file, ctx, &mut out);
        }
    }
    out.sort_by(|a, b| {
        crate::util::cmp_ignore_ascii_case(&a.path, &b.path).then_with(|| a.detail.cmp(&b.detail))
    });
    out.dedup();
    out
}

fn check_patch_suffix(
    file: &AuthoredFile,
    ctx: &AuthoringContext,
    out: &mut Vec<AuthoringProblem>,
) {
    let name = file.path.rsplit('/').next().unwrap_or(&file.path);
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    if let (Some((_, suffix)), Some(mod_id)) = (stem.rsplit_once("__"), &ctx.mod_id)
        && !suffix.eq_ignore_ascii_case(mod_id)
    {
        out.push(problem(
            file,
            true,
            format!(
                "patch suffix is {suffix}, modid is {mod_id}: the Animation Framework keys patches by modid, so this patch may never apply"
            ),
        ));
    }
}

// ── Sound packs ─────────────────────────────────────────

struct Section {
    name: String,
    /// (key, value, line), file order, repeats kept.
    entries: Vec<(String, String, usize)>,
}

impl Section {
    fn get(&self, key: &str) -> Option<&(String, String, usize)> {
        self.entries
            .iter()
            .find(|(k, _, _)| k.eq_ignore_ascii_case(key))
    }
    fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    fn values(&self, key: &str) -> Vec<&str> {
        self.entries
            .iter()
            .filter(|(k, _, _)| k.eq_ignore_ascii_case(key))
            .flat_map(|(_, v, _)| v.split(',').map(str::trim))
            .filter(|v| !v.is_empty())
            .collect()
    }
}

fn split_list(value: &str) -> Vec<&str> {
    value
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .collect()
}

fn check_sound_pack(
    file: &AuthoredFile,
    ctx: &AuthoringContext,
    moods: &BTreeSet<String>,
    out: &mut Vec<AuthoringProblem>,
) {
    let text = String::from_utf8_lossy(&file.bytes);
    // Section order + duplicate detection from the raw
    // parse (parse_ini keeps every entry with its line).
    let mut sections: Vec<Section> = Vec::new();
    for entry in parse_ini(&text) {
        if entry.section.is_empty() {
            out.push(problem(
                file,
                false,
                format!(
                    "line {}: key {} outside any [section]",
                    entry.line, entry.key
                ),
            ));
            continue;
        }
        match sections
            .iter_mut()
            .find(|s| s.name.eq_ignore_ascii_case(&entry.section))
        {
            Some(section) => section.entries.push((entry.key, entry.value, entry.line)),
            None => sections.push(Section {
                name: entry.section,
                entries: vec![(entry.key, entry.value, entry.line)],
            }),
        }
    }
    if sections.is_empty() {
        out.push(problem(
            file,
            false,
            "empty Sound pack INI: no [section] defines a sound, voice line or mood",
        ));
        return;
    }
    let ini_dir = file
        .path
        .rsplit_once('/')
        .map_or("", |(dir, _)| dir)
        .to_ascii_lowercase();
    for section in &sections {
        if !section
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        {
            out.push(problem(
                file,
                false,
                format!(
                    "[{}]: section names may contain letters, digits, '_', '.' and '-' only",
                    section.name
                ),
            ));
        }
        // Duplicate keys: only ReplacesVoice may repeat.
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for (key, _, line) in &section.entries {
            let lower = key.to_ascii_lowercase();
            if lower != "replacesvoice"
                && let Some(first) = seen.insert(lower, *line)
            {
                out.push(problem(
                    file,
                    false,
                    format!(
                        "[{}] {key} given twice (lines {first} and {line}); the later value wins upstream",
                        section.name
                    ),
                ));
            }
        }
        if section.has("Voice") {
            check_voice_section(file, section, ctx, moods, out);
        } else if section.has("Adjusts") {
            check_keys(file, section, &["Adjusts", "Volume"], out);
            for event in section.values("Adjusts") {
                check_event(file, section, "Adjusts", event, out);
            }
            check_range(file, section, "Volume", 0.0, 4.0, out);
        } else if section.has("Poses") {
            check_keys(file, section, &["Poses", "MaxStrength"], out);
            check_range(file, section, "MaxStrength", 0.0, 2.0, out);
            if let Some((_, poses, _)) = section.get("Poses") {
                for pose in split_list(poses) {
                    match pose.rsplit_once(':') {
                        Some((name, weight)) => {
                            if !(name.starts_with("C_")
                                || name.starts_with("L_")
                                || name.starts_with("R_"))
                            {
                                out.push(problem(file, false, format!(
                                    "[{}] Poses: {name} does not start with C_/L_/R_ (face-rig pose name without the FA_POSE_ prefix)",
                                    section.name
                                )));
                            }
                            match weight.trim().parse::<f64>() {
                                Ok(w) if (0.0..=2.0).contains(&w) => {}
                                _ => out.push(problem(
                                    file,
                                    false,
                                    format!(
                                        "[{}] Poses: {pose} weight is not a number in 0..2",
                                        section.name
                                    ),
                                )),
                            }
                        }
                        None => out.push(problem(
                            file,
                            false,
                            format!("[{}] Poses: {pose} is not name:weight", section.name),
                        )),
                    }
                }
            }
        } else if section.has("Files")
            || section.has("File")
            || section.has("Events")
            || section.has("Event")
        {
            check_sound_section(file, section, ctx, &ini_dir, out);
        } else {
            out.push(problem(
                file,
                false,
                format!(
                    "[{}]: not a sound (Files/Events), voice line (Voice), adjustment (Adjusts) or mood (Poses) section; keys present: {}",
                    section.name,
                    section
                        .entries
                        .iter()
                        .map(|(k, _, _)| k.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
    }
}

fn check_keys(
    file: &AuthoredFile,
    section: &Section,
    known: &[&str],
    out: &mut Vec<AuthoringProblem>,
) {
    for (key, _, line) in &section.entries {
        if !known.iter().any(|k| k.eq_ignore_ascii_case(key)) {
            out.push(problem(
                file,
                false,
                format!(
                    "[{}] line {line}: unknown key {key} (not in the tracked upstream docs; may be newer than {DOCS_TRACKED})",
                    section.name
                ),
            ));
        }
    }
}

fn check_range(
    file: &AuthoredFile,
    section: &Section,
    key: &str,
    lo: f64,
    hi: f64,
    out: &mut Vec<AuthoringProblem>,
) {
    if let Some((_, value, line)) = section.get(key) {
        match value.trim().parse::<f64>() {
            Ok(v) if (lo..=hi).contains(&v) => {}
            Ok(v) => out.push(problem(
                file,
                false,
                format!(
                    "[{}] line {line}: {key} = {v} is outside {lo}..{hi}",
                    section.name
                ),
            )),
            Err(_) => out.push(problem(
                file,
                false,
                format!(
                    "[{}] line {line}: {key} = {value:?} is not a number",
                    section.name
                ),
            )),
        }
    }
}

fn check_bool(file: &AuthoredFile, section: &Section, key: &str, out: &mut Vec<AuthoringProblem>) {
    if let Some((_, value, line)) = section.get(key)
        && !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "true" | "false" | "1" | "0" | "yes" | "no"
        )
    {
        out.push(problem(
            file,
            false,
            format!(
                "[{}] line {line}: {key} = {value:?} is not true/false",
                section.name
            ),
        ));
    }
}

fn check_event(
    file: &AuthoredFile,
    section: &Section,
    key: &str,
    event: &str,
    out: &mut Vec<AuthoringProblem>,
) {
    if !event.to_ascii_lowercase().starts_with("event:/") {
        out.push(problem(
            file,
            false,
            format!(
                "[{}] {key}: {event:?} is not a game sound event path (event:/…)",
                section.name
            ),
        ));
    }
}

fn check_sound_section(
    file: &AuthoredFile,
    section: &Section,
    ctx: &AuthoringContext,
    ini_dir: &str,
    out: &mut Vec<AuthoringProblem>,
) {
    check_keys(
        file,
        section,
        &[
            "Files",
            "File",
            "Events",
            "Event",
            "Bus",
            "Space",
            "Volume",
            "VolumeVariation",
            "Pitch",
            "PitchVariation",
            "MinDistance",
            "MaxDistance",
            "Loop",
            "Stream",
            "MaxInstances",
            "Cooldown",
            "Replaces",
            "ReplacesFor",
            "PlayAt",
            "KeepOriginal",
        ],
        out,
    );
    for key in ["Files", "File"] {
        for rel in section.values(key) {
            let normalized = rel.replace('\\', "/");
            if normalized.split('/').any(|p| p == "..") || normalized.starts_with('/') {
                out.push(problem(
                    file,
                    false,
                    format!(
                        "[{}] {key}: {rel:?} escapes the pack folder; files are relative to the INI",
                        section.name
                    ),
                ));
                continue;
            }
            if ![".ogg", ".wav", ".mp3", ".flac"]
                .iter()
                .any(|ext| ends_with_ignore_case(&normalized, ext))
            {
                out.push(problem(
                    file,
                    false,
                    format!(
                        "[{}] {key}: {rel:?} is not WAV/OGG/MP3/FLAC, the formats the framework plays",
                        section.name
                    ),
                ));
            }
            let shipped = format!("{ini_dir}/{}", normalized.to_ascii_lowercase());
            if !ctx.shipped.contains(&shipped)
                && !ctx.shipped.contains(&normalized.to_ascii_lowercase())
            {
                out.push(problem(
                    file,
                    false,
                    format!(
                        "[{}] {key}: {rel} not found beside the INI in this mod (loose or packed)",
                        section.name
                    ),
                ));
            }
        }
    }
    for key in ["Events", "Event", "Replaces"] {
        for event in section.values(key) {
            check_event(file, section, key, event, out);
        }
    }
    if let Some((_, bus, line)) = section.get("Bus")
        && !BUS_ALIASES
            .iter()
            .any(|b| b.eq_ignore_ascii_case(bus.trim()))
        && !bus.trim().to_ascii_lowercase().starts_with("bus:/")
    {
        out.push(problem(
            file,
            false,
            format!(
                "[{}] line {line}: Bus = {bus:?} is not an alias ({}) or a bus:/ path",
                section.name,
                BUS_ALIASES.join("/")
            ),
        ));
    }
    if let Some((_, space, line)) = section.get("Space")
        && !matches!(space.trim().to_ascii_lowercase().as_str(), "3d" | "2d")
    {
        out.push(problem(
            file,
            false,
            format!(
                "[{}] line {line}: Space = {space:?} is not 3d/2d",
                section.name
            ),
        ));
    }
    check_range(file, section, "Volume", 0.0, 4.0, out);
    check_range(file, section, "VolumeVariation", 0.0, 1.0, out);
    check_range(file, section, "Pitch", 0.25, 4.0, out);
    check_range(file, section, "PitchVariation", 0.0, 0.75, out);
    check_range(file, section, "Cooldown", 0.0, f64::MAX, out);
    let dist = |key: &str| {
        section
            .get(key)
            .and_then(|(_, v, _)| v.trim().parse::<f64>().ok())
    };
    check_range(file, section, "MinDistance", 0.0, f64::MAX, out);
    check_range(file, section, "MaxDistance", 0.0, f64::MAX, out);
    if let (Some(min), Some(max)) = (dist("MinDistance"), dist("MaxDistance"))
        && min > max
    {
        out.push(problem(
            file,
            false,
            format!(
                "[{}] MinDistance {min} exceeds MaxDistance {max}; the sound is silent everywhere",
                section.name
            ),
        ));
    }
    if let Some((_, value, line)) = section.get("MaxInstances") {
        match value.trim().parse::<i64>() {
            Ok(v) if (1..=64).contains(&v) => {}
            _ => out.push(problem(
                file,
                false,
                format!(
                    "[{}] line {line}: MaxInstances = {value:?} is not an integer in 1..64",
                    section.name
                ),
            )),
        }
    }
    for key in ["Loop", "Stream", "KeepOriginal"] {
        check_bool(file, section, key, out);
    }
    if let Some((_, play_at, line)) = section.get("PlayAt")
        && let Some((_, value)) = play_at.rsplit_once(':')
        && value.trim().parse::<f64>().is_err()
    {
        out.push(problem(
            file,
            false,
            format!(
                "[{}] line {line}: PlayAt = {play_at:?} is not <parameter> or <parameter>:<number>",
                section.name
            ),
        ));
    }
}

fn check_voice_section(
    file: &AuthoredFile,
    section: &Section,
    ctx: &AuthoringContext,
    moods: &BTreeSet<String>,
    out: &mut Vec<AuthoringProblem>,
) {
    check_keys(
        file,
        section,
        &[
            "Voice",
            "TextKey",
            "Speaker",
            "Display",
            "Cooldown",
            "Mood",
            "MoodStrength",
            "MoodPoses",
            "ReplacesVoice",
            "CutsceneActors",
        ],
        out,
    );
    let takes = section.values("Voice");
    if takes.is_empty() {
        out.push(problem(
            file,
            false,
            format!("[{}] Voice names no recording", section.name),
        ));
    }
    for take in &takes {
        let normalized = take.replace('\\', "/");
        if ends_with_ignore_case(&normalized, ".ogg") {
            out.push(problem(
                file,
                false,
                format!(
                    "[{}] Voice: {take:?} carries the .ogg extension; voice paths omit it (Localization/dialog/…)",
                    section.name
                ),
            ));
        }
        let rest = normalized
            .get(.."localization/".len())
            .filter(|p| p.eq_ignore_ascii_case("localization/"))
            .map(|_| &normalized["localization/".len()..]);
        match rest {
            None => out.push(problem(
                file,
                false,
                format!(
                    "[{}] Voice: {take:?} does not start with Localization/ (recordings live in the localization paks)",
                    section.name
                ),
            )),
            Some(rest) => {
                // Recording ships as Localization/<lang>/<rest>.ogg
                // (loose tree or voice pak entry <lang>/<rest>.ogg
                // or bare <rest>.ogg inside the language pak).
                let stem = rest
                    .strip_suffix(".ogg")
                    .or_else(|| rest.strip_suffix(".OGG"))
                    .unwrap_or(rest)
                    .to_ascii_lowercase();
                let found = ctx.voice_recordings.iter().any(|rec| {
                    rec == &format!("{stem}.ogg")
                        || rec
                            .rsplit_once('/')
                            .is_some_and(|(_, tail)| {
                                rec.ends_with(&format!("/{stem}.ogg")) && !tail.is_empty()
                            })
                }) || ctx
                    .shipped
                    .iter()
                    .any(|p| p.ends_with(&format!("/{stem}.ogg")));
                if !found {
                    out.push(problem(
                        file,
                        false,
                        format!(
                            "[{}] Voice: recording {take} not found in this mod's Localization (loose <language>/ tree or voice pak); the base game or another mod may provide it",
                            section.name
                        ),
                    ));
                }
            }
        }
    }
    let text_keys = section.values("TextKey");
    if !text_keys.is_empty() && text_keys.len() != 1 && text_keys.len() != takes.len() {
        out.push(problem(
            file,
            false,
            format!(
                "[{}] TextKey names {} key(s) for {} take(s); one shared key or one per take",
                section.name,
                text_keys.len(),
                takes.len()
            ),
        ));
    }
    for key in &text_keys {
        if !ctx.defined_keys.contains(*key) {
            out.push(problem(
                file,
                false,
                format!(
                    "[{}] TextKey {key} is not defined in this mod's localisation; the subtitle shows the raw key unless the base game/another mod defines it",
                    section.name
                ),
            ));
        }
    }
    if let Some((_, display, line)) = section.get("Display")
        && !matches!(
            display.trim().to_ascii_lowercase().as_str(),
            "subtitle" | "bubble" | "both" | "none"
        )
    {
        out.push(problem(
            file,
            false,
            format!(
                "[{}] line {line}: Display = {display:?} is not subtitle/bubble/both/none",
                section.name
            ),
        ));
    }
    if text_keys.is_empty()
        && section
            .get("Display")
            .is_some_and(|(_, d, _)| !d.trim().eq_ignore_ascii_case("none"))
    {
        out.push(problem(
            file,
            false,
            format!(
                "[{}] Display asks for text but no TextKey names it; the line plays with no subtitle/bubble",
                section.name
            ),
        ));
    }
    check_range(file, section, "Cooldown", 0.0, f64::MAX, out);
    check_range(file, section, "MoodStrength", 0.0, 2.0, out);
    if let Some((_, mood, _)) = section.get("Mood")
        && !moods.contains(&mood.trim().to_ascii_lowercase())
    {
        out.push(problem(
            file,
            false,
            format!(
                "[{}] Mood = {} is not a default mood ({}) nor defined by a pack in this mod; another pack may define it",
                section.name,
                mood.trim(),
                DEFAULT_MOODS.join("/")
            ),
        ));
    }
}

// ── Animation patches ───────────────────────────────────

fn check_clipswaps(file: &AuthoredFile, _ctx: &AuthoringContext, out: &mut Vec<AuthoringProblem>) {
    let Some(root) = crate::xml::parse(&file.bytes) else {
        out.push(problem(file, true, "clipswaps XML does not parse"));
        return;
    };
    if !root.tag.eq_ignore_ascii_case("ClipSwaps") {
        out.push(problem(
            file,
            true,
            format!("root is <{}>, expected <ClipSwaps>", root.tag),
        ));
        return;
    }
    let mut froms: BTreeSet<String> = BTreeSet::new();
    for child in &root.children {
        if !child.tag.eq_ignore_ascii_case("Swap") {
            out.push(problem(
                file,
                true,
                format!(
                    "<{}> inside <ClipSwaps>; only <Swap from= to=> is documented",
                    child.tag
                ),
            ));
            continue;
        }
        let from = child.attr("from").unwrap_or("").trim();
        let to = child.attr("to").unwrap_or("").trim();
        if from.is_empty() || to.is_empty() {
            out.push(problem(
                file,
                true,
                format!("<Swap from={from:?} to={to:?}>: both clip names are required"),
            ));
        } else if from.eq_ignore_ascii_case(to) {
            out.push(problem(
                file,
                true,
                format!("<Swap> {from} -> {to} swaps a clip for itself"),
            ));
        }
        if !from.is_empty() && !froms.insert(from.to_ascii_lowercase()) {
            out.push(problem(
                file,
                true,
                format!("<Swap> from {from} given twice; the later swap wins upstream"),
            ));
        }
        for (name, _) in &child.attrs {
            if !name.eq_ignore_ascii_case("from") && !name.eq_ignore_ascii_case("to") {
                out.push(problem(
                    file,
                    true,
                    format!("<Swap> unknown attribute {name} (not in the tracked upstream docs)"),
                ));
            }
        }
    }
    if root.children.is_empty() {
        out.push(problem(file, true, "empty <ClipSwaps>: no clip is swapped"));
    }
}

fn check_controllerdefs(file: &AuthoredFile, out: &mut Vec<AuthoringProblem>) {
    let Some(root) = crate::xml::parse(&file.bytes) else {
        out.push(problem(file, true, "controllerdefs XML does not parse"));
        return;
    };
    if !root.tag.eq_ignore_ascii_case("ControllerDef") {
        out.push(problem(
            file,
            true,
            format!("root is <{}>, expected <ControllerDef>", root.tag),
        ));
        return;
    }
    for section in &root.children {
        match section.tag.as_str() {
            "FragmentDefs" => {
                for fragment in &section.children {
                    check_mode(file, fragment, out);
                    for over in &fragment.children {
                        if !over.tag.eq_ignore_ascii_case("Override") {
                            out.push(problem(file, true, format!(
                                "<{}> inside <{}>; only <Override tags= scopes=> is documented",
                                over.tag, fragment.tag
                            )));
                            continue;
                        }
                        check_mode(file, over, out);
                        if over.attr("tags").is_none_or(|t| t.trim().is_empty())
                            && over.attr("fragTags").is_none_or(|t| t.trim().is_empty())
                        {
                            out.push(problem(file, true, format!(
                                "<{}><Override> names no tags/fragTags to match",
                                fragment.tag
                            )));
                        }
                    }
                }
            }
            "ScopeDefs" | "ScopeContextDefs" | "FragmentDefsImports" => {}
            other => out.push(problem(
                file,
                true,
                format!(
                    "<{other}> inside <ControllerDef>; documented sections are FragmentDefs/ScopeDefs/ScopeContextDefs/FragmentDefsImports"
                ),
            )),
        }
    }
}

fn check_mode(file: &AuthoredFile, node: &crate::xml::XmlNode, out: &mut Vec<AuthoringProblem>) {
    if let Some(mode) = node.attr("Mode")
        && !matches!(
            mode.trim().to_ascii_lowercase().as_str(),
            "replace" | "append" | "remove"
        )
    {
        out.push(problem(
            file,
            true,
            format!("<{}> Mode={mode:?} is not replace/append/remove", node.tag),
        ));
    }
}

fn check_adb_patch(file: &AuthoredFile, out: &mut Vec<AuthoringProblem>) {
    let Some(db) = AnimDb::parse(&file.bytes) else {
        out.push(problem(file, true, "patch .adb does not parse as <AnimDB>"));
        return;
    };
    let mut any = false;
    for section in &db.sections {
        match section {
            AnimDbSection::FragmentList(list) => {
                for group in &list.groups {
                    let mut keys: BTreeSet<String> = BTreeSet::new();
                    for fragment in group.fragments() {
                        any = true;
                        check_fragment_mode(file, group, fragment, out);
                        let key = option_key(fragment);
                        if !keys.insert(key.clone()) {
                            out.push(problem(file, true, format!(
                                "fragment {}: two options with the same Tags/FragTags ({key}); upstream matches options by that key, so one replaces the other",
                                group.id
                            )));
                        }
                    }
                }
            }
            AnimDbSection::FragmentBlendList(list) => {
                any |= !list.blends.is_empty();
            }
            AnimDbSection::SubAdbs(sub) => {
                any |= !sub.sub_dbs.is_empty();
                for entry in &sub.sub_dbs {
                    if entry.file.as_deref().is_none_or(|f| f.trim().is_empty()) {
                        out.push(problem(file, true, "<SubADB> without a File attribute"));
                    }
                }
            }
            AnimDbSection::Unknown(node) => {
                out.push(problem(
                    file,
                    true,
                    format!(
                        "<{}> section in patch .adb; documented sections are FragmentList/FragmentBlendList/SubADBs",
                        node.tag
                    ),
                ));
            }
        }
    }
    if !any {
        out.push(problem(
            file,
            true,
            "patch .adb changes nothing (no fragment options, blends or sub-databases)",
        ));
    }
}

fn fragment_mode(fragment: &Fragment) -> Option<&str> {
    fragment
        .extra_attrs
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("Mode"))
        .map(|(_, v)| v.as_str())
}

fn check_fragment_mode(
    file: &AuthoredFile,
    group: &FragmentGroup,
    fragment: &Fragment,
    out: &mut Vec<AuthoringProblem>,
) {
    if let Some(mode) = fragment_mode(fragment)
        && !matches!(
            mode.trim().to_ascii_lowercase().as_str(),
            "replace" | "append" | "remove"
        )
    {
        out.push(problem(
            file,
            true,
            format!(
                "fragment {} option Mode={mode:?} is not replace/append/remove",
                group.id
            ),
        ));
    }
}

/// Option identity upstream: fragment + Tags + FragTags
/// (tag order-insensitive), never GUID.
fn option_key(fragment: &Fragment) -> String {
    let norm = |tags: &Option<String>| {
        let mut parts: Vec<String> = tags
            .as_deref()
            .unwrap_or("")
            .split('+')
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        parts.sort();
        parts.join("+")
    };
    format!("{}|{}", norm(&fragment.tags), norm(&fragment.frag_tags))
}

// ── Scaffold ────────────────────────────────────────────

/// Starter Sound pack INI for a mod: one sound section
/// (commented file list to fill in) and a commented voice
/// line showing the subtitle/lip-sync shape. Comments
/// carry the layout rules so the file teaches in place.
#[must_use]
pub fn sound_pack_scaffold(mod_id: &str) -> String {
    format!(
        "; Sound Framework pack for {mod_id} — every .ini in SoundFramework/ is a pack.\n\
         ; Sounds: files sit loose beside this INI. Voice lines: recordings go in\n\
         ; Localization/<language>/dialog/{mod_id}/ (packed into the language pak),\n\
         ; text keys in Localization/<Language>_xml/text__{mod_id}.xml.\n\
         ; Docs: https://github.com/tkhquang/KCD2Tools/blob/main/SoundFramework/docs/MODDING.md\n\
         ; ({DOCS_TRACKED})\n\
         \n\
         [{mod_id}_bell]\n\
         Files = bell_1.ogg, bell_2.ogg\n\
         Bus = world\n\
         Space = 3d\n\
         Volume = 0.8\n\
         MaxDistance = 60\n\
         \n\
         ; Voice line example (uncomment and ship the recording + text key):\n\
         ; [{mod_id}_hello]\n\
         ; Voice = Localization/dialog/{mod_id}/{mod_id}_hello_01\n\
         ; TextKey = {mod_id}_hello_01\n\
         ; Speaker = soul_ui_name_guard\n\
         ; Display = subtitle\n\
         ; Mood = happy\n\
         ; MoodStrength = 0.8\n"
    )
}

/// Create `SoundFramework/<modid>_sounds.ini` in a mod
/// folder. Refuses to overwrite an existing pack.
pub fn scaffold_sound_pack(mod_dir: &Path, mod_id: &str) -> Result<PathBuf> {
    if !crate::mods::mod_id_valid(mod_id) {
        return Err(Error::msg(format!("invalid mod id: {mod_id}")));
    }
    let dir = mod_dir.join("SoundFramework");
    let dest = dir.join(format!("{mod_id}_sounds.ini"));
    if dest.symlink_metadata().is_ok() {
        return Err(Error::msg(format!(
            "refusing to overwrite existing {}",
            dest.display()
        )));
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::write(&dest, sound_pack_scaffold(mod_id))?;
    Ok(dest)
}

// ── Animation patch export ──────────────────────────────

/// Result of diffing a modified database against vanilla.
#[derive(Debug, Clone, PartialEq)]
pub struct AdbPatch {
    pub db: AnimDb,
    pub changed_options: usize,
    pub removed_options: usize,
    pub changed_blends: usize,
    pub added_sub_dbs: usize,
    pub warnings: Vec<String>,
}

impl AdbPatch {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.changed_options == 0
            && self.removed_options == 0
            && self.changed_blends == 0
            && self.added_sub_dbs == 0
    }
}

/// Build the Animation Framework patch holding only what
/// `modified` changes vs `vanilla`: changed/new fragment
/// options (matched by Tags/FragTags, GUIDs kept from the
/// modified copy), `Mode="remove"` stubs for deleted
/// options, changed blend variants, and new sub-database
/// entries. Identical groups/blends are omitted whole —
/// shipping a copy would replace other mods' changes
/// upstream. Unknown sections that differ cannot be
/// expressed as a patch and are warned about by name,
/// never silently carried.
#[must_use]
pub fn adb_patch(vanilla: &AnimDb, modified: &AnimDb) -> AdbPatch {
    let mut warnings = Vec::new();
    // No trivia backing: a patch is a subset document,
    // not an edit of the modified file, so it serializes
    // canonically rather than diff-syncing into it.
    let mut patch = AnimDb::default();
    patch.frag_def.clone_from(&modified.frag_def);
    patch.tag_def.clone_from(&modified.tag_def);
    let (mut changed_options, mut removed_options) = (0usize, 0usize);
    let vanilla_groups = groups_by_id(vanilla);
    let mut patch_groups: Vec<FragmentGroup> = Vec::new();
    for group in modified_groups(modified) {
        let vanilla_group = vanilla_groups.get(&group.id.to_ascii_lowercase());
        let mut children: Vec<FragmentGroupChild> = Vec::new();
        let vanilla_options: BTreeMap<String, &Fragment> = vanilla_group
            .map(|g| g.fragments().map(|f| (option_key(f), f)).collect())
            .unwrap_or_default();
        let mut modified_keys: BTreeSet<String> = BTreeSet::new();
        for fragment in group.fragments() {
            let key = option_key(fragment);
            modified_keys.insert(key.clone());
            match vanilla_options.get(&key) {
                Some(old) if *old == fragment => {}
                _ => {
                    changed_options += 1;
                    children.push(FragmentGroupChild::Fragment(fragment.clone()));
                }
            }
        }
        for (key, old) in &vanilla_options {
            if !modified_keys.contains(key) {
                removed_options += 1;
                let mut stub = Fragment {
                    tags: old.tags.clone(),
                    frag_tags: old.frag_tags.clone(),
                    ..Fragment::default()
                };
                stub.extra_attrs
                    .push(("Mode".to_owned(), "remove".to_owned()));
                children.push(FragmentGroupChild::Fragment(stub));
            }
        }
        // Unknown children cannot be diffed by option key;
        // carry a differing set verbatim with a warning.
        let unknown = |g: &FragmentGroup| {
            g.children
                .iter()
                .filter(|c| matches!(c, FragmentGroupChild::Unknown(_)))
                .cloned()
                .collect::<Vec<_>>()
        };
        let (mod_unknown, van_unknown) = (
            unknown(group),
            vanilla_group.map_or_else(Vec::new, |g| unknown(g)),
        );
        if mod_unknown != van_unknown {
            warnings.push(format!(
                "fragment {}: unknown child element(s) differ from vanilla and are carried verbatim; upstream patch semantics for them are undocumented",
                group.id
            ));
            children.extend(mod_unknown);
        }
        if let Some(old) = vanilla_group {
            let (new_count, old_count) = (group.fragments().count(), old.fragments().count());
            if new_count != old_count {
                warnings.push(format!(
                    "fragment {}: option count changes {old_count} -> {new_count}; action tables point at options by GUID and position, so later options shift",
                    group.id
                ));
            }
        }
        if !children.is_empty() {
            patch_groups.push(FragmentGroup {
                id: group.id.clone(),
                extra_attrs: group.extra_attrs.clone(),
                children,
            });
        }
    }
    // Groups deleted whole: remove every vanilla option.
    let modified_ids: BTreeSet<String> = modified_groups(modified)
        .iter()
        .map(|g| g.id.to_ascii_lowercase())
        .collect();
    for (id, group) in &vanilla_groups {
        if !modified_ids.contains(id) && group.fragments().next().is_some() {
            let children = group
                .fragments()
                .map(|old| {
                    removed_options += 1;
                    let mut stub = Fragment {
                        tags: old.tags.clone(),
                        frag_tags: old.frag_tags.clone(),
                        ..Fragment::default()
                    };
                    stub.extra_attrs
                        .push(("Mode".to_owned(), "remove".to_owned()));
                    FragmentGroupChild::Fragment(stub)
                })
                .collect();
            patch_groups.push(FragmentGroup {
                id: group.id.clone(),
                extra_attrs: Vec::new(),
                children,
            });
        }
    }
    patch_groups.sort_by_cached_key(|g| g.id.to_ascii_lowercase());
    if !patch_groups.is_empty() {
        patch
            .sections
            .push(AnimDbSection::FragmentList(FragmentList {
                extra_attrs: Vec::new(),
                groups: patch_groups,
            }));
    }
    // Blends: changed/new variants only.
    let mut changed_blends = 0usize;
    let vanilla_blends = blends_by_key(vanilla);
    let mut patch_blends: Vec<FragmentBlend> = Vec::new();
    for blend in modified_blends(modified) {
        let key = blend_key(blend);
        let old = vanilla_blends.get(&key);
        let variants: Vec<_> = blend
            .variants
            .iter()
            .filter(|variant| {
                let vkey = variant_key(variant);
                old.and_then(|b| b.variants.iter().find(|v| variant_key(v) == vkey))
                    .is_none_or(|old_variant| old_variant != *variant)
            })
            .cloned()
            .collect();
        if !variants.is_empty() || old.is_none() {
            changed_blends += variants.len().max(1);
            patch_blends.push(FragmentBlend {
                variants,
                ..blend.clone()
            });
        }
    }
    if !patch_blends.is_empty() {
        patch
            .sections
            .push(AnimDbSection::FragmentBlendList(FragmentBlendList {
                extra_attrs: Vec::new(),
                blends: patch_blends,
                extra_children: Vec::new(),
            }));
    }
    // Sub-databases: new File entries only.
    let vanilla_subs: BTreeSet<String> = sub_db_files(vanilla);
    let new_subs: Vec<_> = modified
        .sections
        .iter()
        .filter_map(|s| match s {
            AnimDbSection::SubAdbs(sub) => Some(sub),
            _ => None,
        })
        .flat_map(|sub| sub.sub_dbs.iter())
        .filter(|entry| {
            entry
                .file
                .as_deref()
                .is_some_and(|f| !vanilla_subs.contains(&f.to_ascii_lowercase()))
        })
        .cloned()
        .collect();
    let added_sub_dbs = new_subs.len();
    if !new_subs.is_empty() {
        patch.sections.push(AnimDbSection::SubAdbs(SubAdbs {
            extra_attrs: Vec::new(),
            sub_dbs: new_subs,
            extra_children: Vec::new(),
        }));
    }
    // Unknown root sections differing: named, not carried.
    let unknown_sections = |db: &AnimDb| {
        db.sections
            .iter()
            .filter_map(|s| match s {
                AnimDbSection::Unknown(node) => Some(node.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let (mod_unknown, van_unknown) = (unknown_sections(modified), unknown_sections(vanilla));
    if mod_unknown != van_unknown {
        let names: Vec<&str> = mod_unknown.iter().map(|n| n.tag.as_str()).collect();
        warnings.push(format!(
            "unknown root section(s) {} differ from vanilla; no documented patch shape, omitted from the patch",
            names.join(", ")
        ));
    }
    warnings.sort();
    AdbPatch {
        db: patch,
        changed_options,
        removed_options,
        changed_blends,
        added_sub_dbs,
        warnings,
    }
}

fn modified_groups(db: &AnimDb) -> Vec<&FragmentGroup> {
    db.sections
        .iter()
        .filter_map(|s| match s {
            AnimDbSection::FragmentList(list) => Some(list),
            _ => None,
        })
        .flat_map(|list| list.groups.iter())
        .collect()
}

fn groups_by_id(db: &AnimDb) -> BTreeMap<String, &FragmentGroup> {
    modified_groups(db)
        .into_iter()
        .map(|g| (g.id.to_ascii_lowercase(), g))
        .collect()
}

fn modified_blends(db: &AnimDb) -> Vec<&FragmentBlend> {
    db.sections
        .iter()
        .filter_map(|s| match s {
            AnimDbSection::FragmentBlendList(list) => Some(list),
            _ => None,
        })
        .flat_map(|list| list.blends.iter())
        .collect()
}

fn blend_key(blend: &FragmentBlend) -> String {
    format!(
        "{}>{}",
        blend.from.to_ascii_lowercase(),
        blend.to.to_ascii_lowercase()
    )
}

fn variant_key(variant: &crate::adb::BlendVariant) -> String {
    let norm = |tags: &str| {
        let mut parts: Vec<String> = tags
            .split('+')
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        parts.sort();
        parts.join("+")
    };
    format!("{}>{}", norm(&variant.from), norm(&variant.to))
}

fn blends_by_key(db: &AnimDb) -> BTreeMap<String, &FragmentBlend> {
    modified_blends(db)
        .into_iter()
        .map(|b| (blend_key(b), b))
        .collect()
}

fn sub_db_files(db: &AnimDb) -> BTreeSet<String> {
    db.sections
        .iter()
        .filter_map(|s| match s {
            AnimDbSection::SubAdbs(sub) => Some(sub),
            _ => None,
        })
        .flat_map(|sub| sub.sub_dbs.iter())
        .filter_map(|entry| entry.file.as_deref())
        .map(str::to_ascii_lowercase)
        .collect()
}

/// Expected patch file name for a database + modid:
/// `kcd_male_database.adb` + `my_mod` ->
/// `kcd_male_database__my_mod.adb`.
#[must_use]
pub fn adb_patch_name(database_file: &str, mod_id: &str) -> String {
    let name = database_file
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(database_file);
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    format!("{stem}__{mod_id}.adb")
}

#[cfg(test)]
mod tests;
