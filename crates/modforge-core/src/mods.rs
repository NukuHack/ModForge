//! Mod-folder logic: ids, validators, loadouts, trash, export backups,
//! starting inventory. Ported from `backend/mods/*`.

use crate::error::{Error, Result};
use crate::pak::{delete_tree_quiet, move_tree};
use crate::props::Properties;
use crate::util::{escape_xml, os_string, random_letters, timestamp, XML_HEADER};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

pub use modforge_parse::mods::{
    classify_mod_id, enable_in_mod_order, mod_id_valid, parse_mod_order, ModIdShape, ModOrder,
};

// ── ModIds ────────────────────────────────────────────────────────────────

/// Shape of one manifest `<supports><version>` entry, as
/// KCD2 reads it. The game is forgiving: `1.*` means any
/// 1.x (effectively any version), `1.5*` means `1.5.*`.
/// Broad forms are allowed everywhere ModForge saves or
/// exports — they warn ("might cause issues": the mod
/// claims game versions it was never tested on), they
/// never block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupportsVersion {
    /// `1.5`, `1.5.6`, `1.5.*`, `1.5*` — a pinned line.
    Pinned,
    /// `*`, `1.*`, `1*` — claims every (future) version.
    Broad,
    /// Not a version shape at all (`bogus`, `1.x`, `1..5`).
    Invalid,
}

#[must_use]
pub fn classify_supports_version(version: &str) -> SupportsVersion {
    let v = version.trim();
    if v == "*" {
        return SupportsVersion::Broad;
    }
    // Comparator / range forms some mods ship (`>=1.5`,
    // `1.4-1.5.*`): pinned when both bounds parse.
    let bound_ok = |s: &str| parse_game_version(s.trim().trim_end_matches(['*', '.'])).is_some();
    for op in [">=", "<=", ">", "<", "==", "="] {
        if let Some(rest) = v.strip_prefix(op) {
            return if bound_ok(rest) {
                SupportsVersion::Pinned
            } else {
                SupportsVersion::Invalid
            };
        }
    }
    if let Some((lo, hi)) = v.split_once('-') {
        return if bound_ok(lo) && bound_ok(hi) {
            SupportsVersion::Pinned
        } else {
            SupportsVersion::Invalid
        };
    }
    // Optional trailing wildcard, attached (`1.5*`) or its
    // own component (`1.5.*`); what remains must be dotted
    // numbers, at least the major.
    let (body, wildcard) = match v.strip_suffix('*') {
        Some(rest) => (rest.strip_suffix('.').unwrap_or(rest), true),
        None => (v, false),
    };
    let mut parts = body.split('.');
    let numeric = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
    let Some(major) = parts.next().filter(|p| numeric(p)) else {
        return SupportsVersion::Invalid;
    };
    let _ = major;
    let rest: Vec<&str> = parts.collect();
    if rest.len() > 2 || !rest.iter().all(|p| numeric(p)) {
        return SupportsVersion::Invalid;
    }
    // No minor pinned: `1`, `1.*`, `1*` claim the whole line.
    // A bare `1` without wildcard is the old invalid shape
    // (game expects at least major.minor) — keep refusing it.
    if rest.is_empty() {
        return if wildcard {
            SupportsVersion::Broad
        } else {
            SupportsVersion::Invalid
        };
    }
    SupportsVersion::Pinned
}

/// Parse a concrete game version (`1.5.6`, optional `v`
/// prefix) into numeric components. Wildcards are not a
/// concrete version.
#[must_use]
pub fn parse_game_version(version: &str) -> Option<Vec<u64>> {
    let v = version.trim();
    let v = v.strip_prefix(['v', 'V']).unwrap_or(v);
    let parts: Vec<&str> = v.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    parts
        .iter()
        .map(|p| {
            (!p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
                .then(|| p.parse::<u64>().ok())
                .flatten()
        })
        .collect()
}

fn cmp_version(a: &[u64], b: &[u64]) -> std::cmp::Ordering {
    let len = a.len().max(b.len());
    let pad = |v: &[u64]| {
        v.iter()
            .copied()
            .chain(std::iter::repeat(0))
            .take(len)
            .collect::<Vec<_>>()
    };
    pad(a).cmp(&pad(b))
}

/// One supports pattern without list separators: `*`,
/// `1.*`, `1.5*`, `1.5.*`, `1.5`, `1.5.6`, a comparator
/// (`>=1.5`, `<1.6`) or a range (`1.4-1.5.*`).
/// `None` = unparseable.
fn supports_pattern_matches(pattern: &str, game: &[u64]) -> Option<bool> {
    let p = pattern.trim();
    if p.is_empty() {
        return None;
    }
    if p == "*" {
        return Some(true);
    }
    for (op, rest) in [
        (">=", p.strip_prefix(">=")),
        ("<=", p.strip_prefix("<=")),
        (">", p.strip_prefix('>')),
        ("<", p.strip_prefix('<')),
        ("==", p.strip_prefix("==")),
        ("=", p.strip_prefix('=')),
    ] {
        if let Some(rest) = rest {
            let bound = parse_game_version(rest.trim().trim_end_matches(['*', '.']))?;
            let ord = cmp_version(game, &bound);
            use std::cmp::Ordering::{Equal, Greater, Less};
            return Some(match op {
                ">=" => ord != Less,
                "<=" => ord != Greater,
                ">" => ord == Greater,
                "<" => ord == Less,
                _ => ord == Equal,
            });
        }
    }
    // Range: dotted versions contain no '-', so the first
    // '-' separates the bounds. Upper bound is a prefix
    // (`1.4-1.5` covers all of 1.5.x), lower is inclusive.
    if let Some((lo, hi)) = p.split_once('-') {
        let lo = parse_game_version(lo.trim().trim_end_matches(['*', '.']))?;
        let hi_body = hi.trim().trim_end_matches('*').trim_end_matches('.');
        let hi = parse_game_version(hi_body)?;
        let game_prefix: Vec<u64> = (0..hi.len())
            .map(|i| game.get(i).copied().unwrap_or(0))
            .collect();
        let below_hi = game_prefix <= hi;
        return Some(cmp_version(game, &lo) != std::cmp::Ordering::Less && below_hi);
    }
    if classify_supports_version(p) == SupportsVersion::Invalid {
        return None;
    }
    let body = p.trim_end_matches('*').trim_end_matches('.');
    let prefix = parse_game_version(body)?;
    // Prefix semantics: `1.5`, `1.5*` and `1.5.*` all cover
    // 1.5.6; `1.*` covers any 1.x; `1.5.6` only that patch.
    Some(
        prefix
            .iter()
            .enumerate()
            .all(|(i, want)| game.get(i).copied().unwrap_or(0) == *want),
    )
}

/// Does one manifest supports entry cover `game`?
/// Entries may carry a comma/semicolon list. `None` when
/// any part is unparseable, even if another part matches —
/// the caller reports that as an error, not a silent pass.
#[must_use]
pub fn supports_version_matches(entry: &str, game: &[u64]) -> Option<bool> {
    let mut matched = false;
    for part in entry.split([',', ';']) {
        matched |= supports_pattern_matches(part, game)?;
    }
    Some(matched)
}

/// Outcome of checking every mod against one game version.
/// Labels are `Name (id)`; the second string is the mod's
/// declared supports entries, verbatim.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ModVersionCheck {
    pub ok: Vec<String>,
    pub unsupported: Vec<(String, String)>,
    pub unparseable: Vec<(String, String)>,
}

#[must_use]
pub fn check_mods_support<'a>(
    mods: impl IntoIterator<Item = (&'a str, &'a str, &'a [String])>,
    game: &[u64],
) -> ModVersionCheck {
    let mut report = ModVersionCheck::default();
    for (name, id, supports) in mods {
        let label = if name.is_empty() || name == id {
            id.to_owned()
        } else {
            format!("{name} ({id})")
        };
        let declared = supports.join(", ");
        if supports.is_empty() {
            report.unparseable.push((label, declared));
            continue;
        }
        let mut matched = false;
        let mut bad = false;
        for entry in supports {
            match supports_version_matches(entry, game) {
                Some(m) => matched |= m,
                None => bad = true,
            }
        }
        if bad {
            report.unparseable.push((label, declared));
        } else if matched {
            report.ok.push(label);
        } else {
            report.unsupported.push((label, declared));
        }
    }
    report.ok.sort();
    report.unsupported.sort();
    report.unparseable.sort();
    report
}

#[must_use]
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut last_underscore = true; // strips leading underscores too
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_lowercase() {
            out.push(c);
            last_underscore = false;
        } else if !last_underscore {
            out.push('_');
            last_underscore = true;
        }
    }
    let mut out = out.trim_end_matches('_').to_owned();
    out.truncate(64);
    let out = out.trim_end_matches('_');
    if out.is_empty() {
        "my_mod".into()
    } else {
        out.into()
    }
}

#[must_use]
pub fn generate_mod_id(prefix: &str, letters: usize) -> String {
    let base = slugify(prefix);
    let suffix = random_letters(letters);
    // Java could exceed 64 chars here; keep the result valid.
    let keep = 64usize.saturating_sub(suffix.len() + 1);
    let base = base[..base.len().min(keep)].trim_end_matches('_');
    format!("{base}_{suffix}")
}

pub fn invalid_mod_ids<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    ids.into_iter().filter(|id| !mod_id_valid(id)).collect()
}

/// Bump the last numeric component of a version string ("1.0" -> "1.1",
/// "0.5.12" -> "0.5.13", "2" -> "3"). Non-numeric versions get ".1"
/// appended ("beta" -> "beta.1"); blank becomes "1.0".
#[must_use]
pub fn bump_version(version: &str) -> String {
    let v = version.trim();
    if v.is_empty() {
        return "1.0".to_owned();
    }
    // trailing digits of the last dot-separated component
    let (head, tail) = match v.rfind('.') {
        Some(i) => (&v[..=i], &v[i + 1..]),
        None => ("", v),
    };
    let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return format!("{v}.1");
    }
    let suffix = &tail[digits.len()..];
    let n: u64 = digits.parse().unwrap_or(u64::MAX - 1);
    format!("{head}{}{suffix}", n.saturating_add(1))
}

/// Cheap content fingerprint of a mod's exported paks (names + sizes +
/// a sampled hash), to detect whether an export actually changed anything.
#[must_use]
pub fn pak_fingerprint(mod_dir: &Path) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut files = Vec::new();
    crate::pak::collect_files(mod_dir, &mut files);
    files.sort();
    for f in files {
        if !f
            .extension()
            .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("pak"))
        {
            continue;
        }
        f.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .hash(&mut hasher);
        // sample head/middle/tail by seeking, so huge paks stay cheap
        if let Ok(mut file) = std::fs::File::open(&f)
            && let Ok(len) = file.metadata().map(|m| m.len())
        {
            use std::io::{Read as _, Seek as _, SeekFrom};
            len.hash(&mut hasher);
            for start in [0, len / 2, len.saturating_sub(4096)] {
                let mut buf = [0u8; 4096];
                if file.seek(SeekFrom::Start(start)).is_ok()
                    && let Ok(n) = file.read(&mut buf)
                {
                    buf[..n].hash(&mut hasher);
                }
            }
        }
    }
    hasher.finish()
}

// ── Recently opened mods ──────────────────────────────────────────────────

/// Most-recent-first mod ids, persisted as Java properties for consistency
/// with the other config files.
#[derive(Debug, Default, Clone)]
pub struct RecentMods {
    pub ids: Vec<String>,
}

impl RecentMods {
    pub const MAX: usize = 8;

    #[must_use]
    pub fn load(path: &Path) -> RecentMods {
        let props = Properties::load(path);
        let ids = props
            .get("recent")
            .map(|v| {
                v.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        RecentMods { ids }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let mut props = Properties::default();
        props.set("recent", self.ids.join("\n"));
        props.save(path, "ModForge recently opened mods")
    }

    pub fn push(&mut self, id: &str) {
        if id.is_empty() {
            return;
        }
        self.ids.retain(|x| x != id);
        self.ids.insert(0, id.to_owned());
        self.ids.truncate(Self::MAX);
    }
}

// ── Validators (return localization keys) ─────────────────────────────────

#[must_use]
pub fn game_dir_problems(dir: &str) -> Vec<&'static str> {
    let path = Path::new(dir);
    if dir.trim().is_empty() || !path.is_dir() {
        return vec!["ui_gamedir_missing"];
    }
    let data = crate::paths::existing_child_ci(path, "Data");
    [
        (!data.is_dir(), "ui_gamedir_no_data"),
        (
            !crate::paths::existing_child_ci(path, "Localization").is_dir(),
            "ui_gamedir_no_localization",
        ),
        (
            !crate::paths::existing_child_ci(&data, "Tables.pak").is_file(),
            "ui_gamedir_no_tables",
        ),
    ]
    .into_iter()
    .filter_map(|(bad, key)| bad.then_some(key))
    .collect()
}

#[must_use]
pub fn author_name_problem(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Some("ui_name_empty".to_owned());
    }
    let lo = trimmed.to_lowercase();
    if ["henry", "hans", "hanush", "brabant", "divish"].contains(&lo.as_str()) {
        return Some(format!("ui_name_{lo}"));
    }
    if lo.contains("radzig") {
        return Some("ui_name_radzig".to_owned());
    }
    None
}

#[must_use]
pub fn is_user_mod(author: &str, user: &str) -> bool {
    !author.is_empty() && author == user
}

// ── Loadouts ──────────────────────────────────────────────────────────────

/// The five save-file loadout slots. An enum, not a string key into a
/// map: unknown slots are unrepresentable and no call can fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, const_enum::VariantName)]
pub enum LoadoutSlot {
    #[name = "Savefile 1"]
    Save1,
    #[name = "Savefile 2"]
    Save2,
    #[name = "Savefile 3"]
    Save3,
    #[name = "Savefile 4"]
    Save4,
    #[name = "Savefile 5"]
    Save5,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loadouts {
    slots: [Vec<String>; 5],
}

impl Loadouts {
    #[must_use]
    pub fn new() -> Self {
        Loadouts::default()
    }
    #[must_use]
    pub fn get(&self, slot: LoadoutSlot) -> &[String] {
        &self.slots[slot.index()]
    }
    pub fn add(&mut self, slot: LoadoutSlot, id: &str) -> bool {
        let list = &mut self.slots[slot.index()];
        if id.trim().is_empty() || list.iter().any(|x| x == id) {
            return false;
        }
        list.push(id.to_owned());
        true
    }
    pub fn remove(&mut self, slot: LoadoutSlot, id: &str) -> bool {
        let list = &mut self.slots[slot.index()];
        let before = list.len();
        list.retain(|x| x != id);
        list.len() != before
    }
    pub fn clear(&mut self, slot: LoadoutSlot) {
        self.slots[slot.index()].clear();
    }
    pub fn move_by(&mut self, slot: LoadoutSlot, id: &str, delta: isize) -> bool {
        let list = &mut self.slots[slot.index()];
        let Some(i) = list.iter().position(|x| x == id) else {
            return false;
        };
        let j = i as isize + delta;
        if j < 0 || j as usize >= list.len() {
            return false;
        }
        list.swap(i, j as usize);
        true
    }
    #[must_use]
    pub fn load(path: &Path) -> Loadouts {
        let mut out = Loadouts::new();
        let props = Properties::load(path);
        for slot in LoadoutSlot::ALL {
            if let Some(value) = props.get(slot.name()) {
                for id in value.lines() {
                    out.add(slot, id.trim());
                }
            }
        }
        out
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut props = Properties::default();
        for slot in LoadoutSlot::ALL {
            props.set(slot.name(), self.get(slot).join("\n"));
        }
        props.save(path, "ModForge loadouts")
    }
}

/// Outcome of [`write_mod_order`]: where it wrote, which
/// pre-existing entries it removed (named, so the caller
/// can warn — removal is the point, never silent), and
/// the backup of the previous file when one existed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModOrderWrite {
    pub path: PathBuf,
    pub removed: Vec<String>,
    pub backup: Option<PathBuf>,
}

/// Apply a loadout to `<modsDir>/mod_order.txt` as the
/// exact whitelist the game reads: the file afterwards
/// lists precisely `ids`, in order, and nothing else —
/// an unlisted mod is disabled in game, so preserving
/// entries outside the loadout (the old behaviour) kept
/// them enabled against the loadout the user applied.
/// That preservation was generic "don't destroy user
/// state", not a Workshop carve-out: nothing in the code,
/// tests or GUIDE ever distinguished Workshop ids, and
/// the whitelist has no second channel for them — a
/// Workshop mod the user wants enabled belongs in the
/// loadout like any other. What is preserved: whole-line
/// comments (verbatim, first) and the inline comment of
/// a kept entry. Removed entries are returned by name
/// and the previous file is kept as `mod_order.txt.bak`.
/// An empty loadout writes a comments-only file (an
/// empty whitelist: nothing enabled) instead of deleting
/// it — deletion meant alphabetical order, i.e. every
/// mod enabled, the opposite of an empty loadout. (That
/// the game reads an empty file as an empty whitelist
/// rather than falling back is the whitelist reading;
/// it is not separately proven in game.)
pub fn write_mod_order(mods_dir: &Path, ids: &[String]) -> Result<ModOrderWrite> {
    std::fs::create_dir_all(mods_dir)?;
    let target = mods_dir.join("mod_order.txt");
    // Non-UTF8/unreadable existing file must not read as
    // empty: rewriting would silently truncate the user's
    // load order. Read before backing up or writing.
    let existing = match std::fs::read_to_string(&target) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let backup = if existing.is_some() {
        let bak = mods_dir.join("mod_order.txt.bak");
        // Best-effort backup; the atomic write below is the
        // operation that must succeed.
        std::fs::copy(&target, &bak).ok().map(|_| bak)
    } else {
        None
    };
    let parsed = parse_mod_order(existing.as_deref().unwrap_or(""));
    // Inline comment per kept entry, keyed lowercase.
    let mut inline: Vec<(String, String)> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    for line in existing.as_deref().unwrap_or("").lines() {
        let t = line.trim().trim_start_matches('\u{feff}').trim();
        if (t.starts_with('#') || t.starts_with(";;")) && !lines.iter().any(|l| l == t) {
            lines.push(t.to_owned());
        } else if let Some((entry, comment)) = t.split_once('#') {
            let entry = entry.trim();
            if !entry.is_empty() {
                inline.push((entry.to_ascii_lowercase(), format!("# {}", comment.trim())));
            }
        }
    }
    let mut written: Vec<String> = Vec::new();
    for id in ids {
        if written.iter().any(|w| w.eq_ignore_ascii_case(id)) {
            continue;
        }
        written.push(id.clone());
        match inline
            .iter()
            .find(|(entry, _)| entry.eq_ignore_ascii_case(id))
        {
            Some((_, comment)) => lines.push(format!("{id} {comment}")),
            None => lines.push(id.clone()),
        }
    }
    let removed: Vec<String> = parsed
        .entries
        .into_iter()
        .filter(|e| !written.iter().any(|w| w.eq_ignore_ascii_case(e)))
        .collect();
    let body = if lines.is_empty() {
        String::new()
    } else {
        lines.join("\n") + "\n"
    };
    crate::util::write_atomic(&target, body.as_bytes())?;
    Ok(ModOrderWrite {
        path: target,
        removed,
        backup,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct BuffParamSum {
    pub key: String,
    pub operation: crate::model::BuffOp,
    pub value: f64,
}

/// Sum buff params grouped by (key, operation), first-seen order.
pub fn aggregate_buff_params(
    params: impl IntoIterator<Item = (String, crate::model::BuffOp, f64)>,
) -> Vec<BuffParamSum> {
    let mut out: Vec<BuffParamSum> = Vec::new();
    for (key, operation, value) in params {
        match out
            .iter_mut()
            .find(|s| s.key == key && s.operation == operation)
        {
            Some(slot) => slot.value += value,
            None => out.push(BuffParamSum {
                key,
                operation,
                value,
            }),
        }
    }
    out
}

// ── Trash ─────────────────────────────────────────────────────────────────

pub fn trash_move(mods_root: &Path, mod_dir: &Path, trash_root: &Path) -> Result<PathBuf> {
    let real_mods = mods_root.canonicalize().map_err(|_| {
        Error::msg(format!(
            "Refusing to delete: not a plain mod folder: {}",
            mod_dir.display()
        ))
    })?;
    let meta = std::fs::symlink_metadata(mod_dir).map_err(|_| {
        Error::msg(format!(
            "Refusing to delete: not a plain mod folder: {}",
            mod_dir.display()
        ))
    })?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(Error::msg(format!(
            "Refusing to delete: not a plain mod folder: {}",
            mod_dir.display()
        )));
    }
    let real_mod = mod_dir.canonicalize().map_err(Error::Io)?;
    if real_mod.parent() != Some(real_mods.as_path()) {
        return Err(Error::msg(format!(
            "Refusing to delete: {} is not directly inside {}",
            mod_dir.display(),
            mods_root.display()
        )));
    }
    std::fs::create_dir_all(trash_root)?;
    let folder = mod_dir
        .file_name()
        .map_or_else(|| "mod".to_owned(), |n| n.to_string_lossy().into_owned());
    let stamp = timestamp(crate::util::TimestampPrecision::Seconds);
    let mut target = trash_root.join(format!("{folder}_{stamp}"));
    let mut n = 2;
    // symlink_metadata, not exists(): a dangling symlink at the
    // target name is still taken (rename/copy must not land on it).
    while target.symlink_metadata().is_ok() {
        target = trash_root.join(format!("{folder}_{stamp}-{n}"));
        n += 1;
    }
    move_tree(mod_dir, &target)?;
    Ok(target)
}

fn sorted_subdirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root).map_or_else(
        |_| Vec::new(),
        |rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                // Plain dirs only: a symlinked Trash/Backups entry
                // is not restorable/prunable as a folder (deleting
                // it unlinks the link, handled elsewhere).
                .filter(|p| {
                    p.symlink_metadata()
                        .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
                })
                .collect()
        },
    );
    dirs.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    dirs
}

#[must_use]
pub fn trash_list(trash_root: &Path) -> Vec<PathBuf> {
    sorted_subdirs(trash_root)
}

#[must_use]
pub fn trash_original_name(entry: &Path) -> String {
    let name = os_string(entry.file_name());
    // strip _yyyyMMdd-HHmmss(-n)?
    if name.len() > 16 && name.is_char_boundary(name.len() - 16) {
        let tail = &name[name.len() - 16..];
        let ok = tail.starts_with('_')
            && tail[1..9].chars().all(|c| c.is_ascii_digit())
            && tail.as_bytes()[9] == b'-'
            && tail[10..].chars().all(|c| c.is_ascii_digit());
        if ok {
            return name[..name.len() - 16].to_string();
        }
    }
    if let Some(dash) = name.rfind('-')
        && name[dash + 1..].chars().all(|c| c.is_ascii_digit())
        && dash > 16
        && name.is_char_boundary(dash - 16)
    {
        let stem = &name[..dash];
        let tail = &stem[stem.len() - 16..];
        if tail.starts_with('_') && tail[1..9].chars().all(|c| c.is_ascii_digit()) {
            return stem[..stem.len() - 16].to_string();
        }
    }
    name
}

pub fn trash_restore(entry: &Path, mods_root: &Path) -> Result<PathBuf> {
    // Mirror trash_move's checks: the entry must be a plain
    // folder directly inside its parent (the Trash root), never
    // a symlink — restoring a link would plant a mod folder that
    // points outside Mods/, and every later scan/export/delete
    // would follow it.
    let meta = std::fs::symlink_metadata(entry).map_err(|_| {
        Error::msg(format!(
            "Refusing to restore: not a plain trash folder: {}",
            entry.display()
        ))
    })?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(Error::msg(format!(
            "Refusing to restore: not a plain trash folder: {}",
            entry.display()
        )));
    }
    if let (Ok(real_entry), Some(parent)) = (entry.canonicalize(), entry.parent())
        && let Ok(real_parent) = parent.canonicalize()
        && real_entry.parent() != Some(real_parent.as_path())
    {
        return Err(Error::msg(format!(
            "Refusing to restore: {} is not directly inside {}",
            entry.display(),
            parent.display()
        )));
    }
    let name = trash_original_name(entry);
    let target = mods_root.join(&name);
    if target.symlink_metadata().is_ok() {
        return Err(Error::msg(format!(
            "A mod folder named '{name}' already exists."
        )));
    }
    std::fs::create_dir_all(mods_root)?;
    move_tree(entry, &target)?;
    Ok(target)
}

// ── Export backups ────────────────────────────────────────────────────────

fn safe_backup_id(mod_id: &str) -> String {
    let cleaned: String = mod_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    // Java let ".." through; keep the backup inside the root.
    let cleaned = cleaned.trim_matches('.');
    if cleaned.is_empty() {
        "mod".into()
    } else {
        cleaned.into()
    }
}

#[must_use]
pub fn backup_list(backup_root: &Path, mod_id: &str) -> Vec<PathBuf> {
    sorted_subdirs(&backup_root.join(safe_backup_id(mod_id)))
}

/// Copy the mod's paks + manifest + cfg (not `_stage`) into
/// `<backupRoot>/<modId>/<timestamp>/`, prune to newest `keep`.
pub fn export_backup(
    mod_dir: &Path,
    backup_root: &Path,
    mod_id: &str,
    keep: usize,
) -> Result<Option<PathBuf>> {
    if !mod_dir.is_dir() {
        return Ok(None);
    }
    let mut files = Vec::new();
    crate::pak::collect_files(mod_dir, &mut files);
    let wanted: Vec<PathBuf> = files
        .into_iter()
        .filter(|f| {
            let rel = f
                .strip_prefix(mod_dir)
                .unwrap_or(f)
                .to_string_lossy()
                .replace('\\', "/");
            if crate::paths::is_stage_rel(&rel) {
                return false;
            }
            let name = os_string(f.file_name()).to_lowercase();
            crate::util::ends_with_ignore_case(&name, ".pak")
                || name == "mod.manifest"
                || name == "mod.cfg"
        })
        .collect();
    if wanted.is_empty() {
        return Ok(None);
    }
    let root = backup_root.join(safe_backup_id(mod_id));
    // Backups live in the config dir and are ModForge-owned: a
    // pre-planted symlink at the backup root would redirect the
    // copy (and the prune below) outside it. Refuse; the caller
    // surfaces this as a backup warning, export still proceeds.
    if root
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(Error::msg(format!(
            "Refusing to back up through symlinked folder {}",
            root.display()
        )));
    }
    std::fs::create_dir_all(&root)?;
    let newest = backup_list(backup_root, mod_id)
        .first()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    let mut stamp = timestamp(crate::util::TimestampPrecision::Millis);
    // same-millisecond safety: bump until after the newest existing name
    let mut tries = 0;
    while newest.as_deref().is_some_and(|n| stamp.as_str() <= n) && tries < 1000 {
        std::thread::sleep(std::time::Duration::from_millis(1));
        stamp = timestamp(crate::util::TimestampPrecision::Millis);
        tries += 1;
    }
    let dest = root.join(&stamp);
    for file in &wanted {
        let rel = file.strip_prefix(mod_dir).unwrap_or(file);
        let target = dest.join(rel);
        crate::pak::ensure_parent(&target)?;
        std::fs::copy(file, &target)?;
    }
    for old in backup_list(backup_root, mod_id)
        .into_iter()
        .skip(keep.max(1))
    {
        delete_tree_quiet(&old);
    }
    Ok(Some(dest))
}

// ── Starting inventory ────────────────────────────────────────────────────

#[must_use]
pub fn starting_inventory_sidecar(mod_dir: &Path) -> PathBuf {
    mod_dir.join("modforge-starting-items.txt")
}

#[must_use]
pub fn starting_inventory_read(mod_dir: &Path) -> Vec<String> {
    std::fs::read_to_string(starting_inventory_sidecar(mod_dir)).map_or_else(
        |_| Vec::new(),
        |text| {
            crate::util::sorted_unique(
                text.lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect(),
            )
        },
    )
}

fn trimmed_names(names: &[String]) -> Vec<&str> {
    crate::util::sorted_unique(
        names
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect(),
    )
}

pub fn starting_inventory_write(mod_dir: &Path, names: &[String]) -> Result<()> {
    let path = starting_inventory_sidecar(mod_dir);
    let names = trimmed_names(names);
    if names.is_empty() {
        // Empty list = no sidecar; already-missing is fine, other
        // errors surface instead of leaving a stale sidecar.
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    crate::util::write_atomic(&path, (names.join("\n") + "\n").as_bytes())
}

#[must_use]
pub fn starting_inventory_xml(names: &[String]) -> Option<String> {
    let names = trimmed_names(names);
    if names.is_empty() {
        return None;
    }
    let mut out = format!(
        "{XML_HEADER}\n<database xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" name=\"barbora\" xsi:noNamespaceSchemaLocation=\"InventoryPreset.xsd\">\n\t<InventoryPresets version=\"2\">\n\t\t<InventoryPreset Name=\"inventory_player_henry\">\n"
    );
    for name in names {
        let _ = writeln!(
            out,
            "\t\t\t<PresetItem Name=\"{}\" Amount=\"1\"/>",
            escape_xml(name).replace("&apos;", "'")
        );
    }
    out.push_str("\t\t</InventoryPreset>\n\t</InventoryPresets>\n</database>\n");
    Some(out)
}

/// Write the patch table into a pak staging root. False when no names.
pub fn starting_inventory_write_table(
    pak_root: &Path,
    mod_id: &str,
    names: &[String],
) -> Result<bool> {
    let Some(xml) = starting_inventory_xml(names) else {
        return Ok(false);
    };
    let path = pak_root
        .join("Libs/Tables/item")
        .join(format!("InventoryPreset__{mod_id}.xml"));
    // US-ASCII like Java: non-ASCII becomes '?'
    let ascii: String = xml
        .chars()
        .map(|c| if c.is_ascii() { c } else { '?' })
        .collect();
    crate::util::write_atomic(&path, ascii.as_bytes())?;
    Ok(true)
}

#[cfg(test)]
mod tests;

// ── Merge order preset + enabled-mod cap ──────────────────────────────────

/// Result of applying a parsed `mod_order.txt` as a merge
/// order preset: the new selection order plus named
/// warnings (missing/duplicate entries, unlisted mods
/// appended). The preset only reorders the ticked
/// selection — it never ticks or unticks: `mod_order.txt`
/// is a whitelist for the game, but the merge selection
/// is the user's explicit pick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModOrderPreset {
    pub order: Vec<String>,
    pub warnings: Vec<String>,
    /// Ticked mods the file listed (matched by id or
    /// folder name, case-insensitive like the game FS).
    pub listed: usize,
}

/// Apply `parsed` to the ticked `selected` ids. `rows`
/// is every installed mod as (id, folder name), so an
/// entry naming an unticked mod is recognized as
/// disabled-by-whitelist rather than missing, and an
/// entry naming nothing installed is warned by name.
/// Ticked mods the file does not list are appended
/// alphabetically by id, with a note naming them.
#[must_use]
pub fn mod_order_preset(
    selected: &[String],
    rows: &[(String, String)],
    parsed: &ModOrder,
) -> ModOrderPreset {
    let mut warnings = parsed.warnings.clone();
    let mut order: Vec<String> = Vec::new();
    // Membership sets: at mod-limit scale (128+ ticked)
    // the linear contains/any scans were quadratic in
    // exactly the case this preset exists for.
    let selected_set: std::collections::HashSet<&str> =
        selected.iter().map(String::as_str).collect();
    let mut ordered_set: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut missing: Vec<&str> = Vec::new();
    for entry in &parsed.entries {
        // Id match wins over folder match; both are
        // case-insensitive.
        let matched = rows
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(entry))
            .or_else(|| {
                rows.iter()
                    .find(|(_, folder)| folder.eq_ignore_ascii_case(entry))
            });
        match matched {
            None => missing.push(entry),
            Some((id, _)) => {
                if selected_set.contains(id.as_str()) && ordered_set.insert(id.as_str()) {
                    order.push(id.clone());
                }
            }
        }
    }
    if !missing.is_empty() {
        let shown: Vec<String> = missing
            .iter()
            .take(12)
            .map(|e| format!("\"{e}\""))
            .collect();
        let more = if missing.len() > shown.len() {
            format!(" (+{} more)", missing.len() - shown.len())
        } else {
            String::new()
        };
        warnings.push(format!(
            "mod_order.txt entries matching no installed mod: {}{more}",
            shown.join(", ")
        ));
    }
    let listed = order.len();
    let mut unlisted: Vec<String> = selected
        .iter()
        .filter(|id| !ordered_set.contains(id.as_str()))
        .cloned()
        .collect();
    if !unlisted.is_empty() {
        unlisted.sort_by(|a, b| crate::util::cmp_ignore_ascii_case(a, b));
        let shown: Vec<String> = unlisted
            .iter()
            .take(12)
            .map(|e| format!("\"{e}\""))
            .collect();
        let more = if unlisted.len() > shown.len() {
            format!(" (+{} more)", unlisted.len() - shown.len())
        } else {
            String::new()
        };
        warnings.push(format!(
            "ticked mods not listed in mod_order.txt (disabled in game) appended \
             alphabetically: {}{more}",
            shown.join(", ")
        ));
        order.extend(unlisted);
    }
    ModOrderPreset {
        order,
        warnings,
        listed,
    }
}

/// Soft enabled-mod warning threshold. The evidence is
/// weak and this number is deliberately conservative:
/// the reference merger tool claims ~150 enabled mods
/// (empirical, "other factors"), its posts report a
/// crash at exactly 128 enabled (127 fine) from two
/// users. Nothing is blocked at any count — the warning
/// names the reports and offers merging as the way down.
pub const ENABLED_MOD_WARN_THRESHOLD: usize = 120;

/// Warning text for an enabled count at/over the
/// threshold; `None` below it.
#[must_use]
pub fn enabled_mod_warning(count: usize) -> Option<String> {
    (count >= ENABLED_MOD_WARN_THRESHOLD).then(|| {
        format!(
            "{count} enabled mods: users report the game crashing around 128 enabled \
             mods (127 fine; another tool claims ~150, other factors unknown). \
             Nothing is blocked — if the game stops starting, merge some mods into \
             one bundle or disable a few."
        )
    })
}
