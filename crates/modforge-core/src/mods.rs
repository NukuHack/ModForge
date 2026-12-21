//! Mod-folder logic: ids, validators, loadouts, trash, export backups,
//! starting inventory. Ported from `backend/mods/*`.

use crate::error::{Error, Result};
use crate::pak::{delete_tree_quiet, move_tree};
use crate::props::Properties;
use crate::util::{escape_xml, os_string, random_letters, timestamp, XML_HEADER};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

// ── ModIds ────────────────────────────────────────────────────────────────

/// Shape of a modid, as ModForge treats it. Preferred is
/// lowercase letters + underscore. Digits are allowed —
/// shipped mods use them (`zfast_forward_r3`) and the game
/// loads those fine; refusing made such a mod unexportable
/// here — but they warn everywhere (editor, export checks,
/// `--validate`), like a broad supports version: kept
/// verbatim, never blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModIdShape {
    /// `^[a-z][a-z_]{0,63}$` — the preferred rule.
    Preferred,
    /// Valid shape, but carries a digit: warn, never block.
    Digits,
    /// Outside `^[a-z][a-z0-9_]{0,63}$` entirely.
    Invalid,
}

#[must_use]
pub fn classify_mod_id(id: &str) -> ModIdShape {
    let valid = id.len() <= 64
        && id.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !valid {
        ModIdShape::Invalid
    } else if id.chars().any(|c| c.is_ascii_digit()) {
        ModIdShape::Digits
    } else {
        ModIdShape::Preferred
    }
}

/// Allowed at all (preferred or digits); digits only warn.
#[must_use]
pub fn mod_id_valid(id: &str) -> bool {
    classify_mod_id(id) != ModIdShape::Invalid
}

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
    [
        (!path.join("Data").is_dir(), "ui_gamedir_no_data"),
        (
            !path.join("Localization").is_dir(),
            "ui_gamedir_no_localization",
        ),
        (
            !path.join("Data/Tables.pak").is_file(),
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadoutSlot {
    Save1,
    Save2,
    Save3,
    Save4,
    Save5,
}

impl LoadoutSlot {
    pub const ALL: [LoadoutSlot; 5] = [
        LoadoutSlot::Save1,
        LoadoutSlot::Save2,
        LoadoutSlot::Save3,
        LoadoutSlot::Save4,
        LoadoutSlot::Save5,
    ];
    #[must_use]
    pub const fn label(self) -> &'static str {
        [
            "Savefile 1",
            "Savefile 2",
            "Savefile 3",
            "Savefile 4",
            "Savefile 5",
        ][self as usize]
    }
    const fn index(self) -> usize {
        self as usize
    }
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
            if let Some(value) = props.get(slot.label()) {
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
            props.set(slot.label(), self.get(slot).join("\n"));
        }
        props.save_atomic(path, "ModForge loadouts")
    }
}

/// Write `<modsDir>/mod_order.txt` atomically; empty list -> 0-byte file.
/// Apply a loadout to `mod_order.txt` without destroying user state:
/// existing comments and entries outside the loadout are preserved
/// (loadout ids first, in order), and the previous file is kept as
/// `mod_order.txt.bak`. An empty loadout deletes the file, which is how
/// the game falls back to alphabetical order.
pub fn write_mod_order(mods_dir: &Path, ids: &[String]) -> Result<PathBuf> {
    std::fs::create_dir_all(mods_dir)?;
    let target = mods_dir.join("mod_order.txt");
    if target.exists() {
        // Best-effort backup; the atomic write below is the
        // operation that must succeed.
        let _ = std::fs::copy(&target, mods_dir.join("mod_order.txt.bak"));
    }
    if ids.is_empty() {
        return match std::fs::remove_file(&target) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(target),
        };
    }
    // Non-UTF8/unreadable existing file must not read as empty:
    // rewriting would silently truncate the user's load order.
    let existing = match std::fs::read_to_string(&target) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let mut lines: Vec<String> = Vec::new();
    // comments first, then the loadout, then everything else that was there
    for line in existing.lines() {
        let t = line.trim();
        if t.starts_with('#') && !lines.iter().any(|l| l == t) {
            lines.push(t.to_owned());
        }
    }
    for id in ids {
        if !lines.contains(id) {
            lines.push(id.clone());
        }
    }
    for line in existing.lines() {
        let t = line.trim().trim_start_matches('\u{feff}').trim();
        if !t.is_empty() && !t.starts_with('#') && !lines.iter().any(|l| l == t) {
            lines.push(t.to_owned());
        }
    }
    crate::util::write_atomic(&target, (lines.join("\n") + "\n").as_bytes())?;
    Ok(target)
}

/// Append a freshly installed mod to `mod_order.txt` when the file exists
/// (otherwise the game loads alphabetically and needs no entry).
pub fn enable_in_mod_order(mods_dir: &Path, id: &str) -> Result<()> {
    let target = mods_dir.join("mod_order.txt");
    if !target.exists() {
        return Ok(());
    }
    let existing = std::fs::read_to_string(&target)?;
    if existing.lines().any(|l| l.trim() == id) {
        return Ok(());
    }
    let mut content = existing;
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str(id);
    content.push('\n');
    crate::util::write_atomic(&target, content.as_bytes())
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
mod tests {
    use super::*;

    use crate::util::temp_dir as temp;

    #[test]
    fn ids() {
        assert!(mod_id_valid("my_mod"));
        // Shipped mods carry digits (zfast_forward_r3):
        // allowed, but classified for the warning.
        assert!(mod_id_valid("my_mod2"));
        assert_eq!(classify_mod_id("my_mod"), ModIdShape::Preferred);
        assert_eq!(classify_mod_id("zfast_forward_r3"), ModIdShape::Digits);
        assert_eq!(classify_mod_id("2mod"), ModIdShape::Invalid);
        assert_eq!(classify_mod_id("My_mod"), ModIdShape::Invalid);
        assert!(!mod_id_valid("2mod"));
        assert!(!mod_id_valid("My_mod"));
        assert!(!mod_id_valid("_mod"));
        assert_eq!(slugify("My Cool Mod!"), "my_cool_mod");
        assert_eq!(slugify("123"), "my_mod");
        for _ in 0..200 {
            assert!(mod_id_valid(&generate_mod_id("new_mod", 8)));
        }
    }

    #[test]
    fn supports_version_shapes() {
        use SupportsVersion::{Broad, Invalid, Pinned};
        for (v, want) in [
            ("1.5", Pinned),
            ("1.5.6", Pinned),
            ("1.5.*", Pinned),
            ("1.5*", Pinned),
            (" 1.5* ", Pinned),
            ("1.*", Broad),
            ("1*", Broad),
            ("*", Broad),
            ("bogus", Invalid),
            ("1", Invalid),
            ("1.x", Invalid),
            ("1..5", Invalid),
            ("1.5.6.7", Invalid),
            ("", Invalid),
            (".*", Invalid),
        ] {
            assert_eq!(classify_supports_version(v), want, "{v:?}");
        }
        for v in [">=1.5", "<1.6", "1.4-1.5.*", "1.4 - 1.5"] {
            assert_eq!(classify_supports_version(v), Pinned, "{v:?}");
        }
    }

    #[test]
    fn supports_matching_and_mod_check() {
        let game = parse_game_version("1.5.6").unwrap();
        for (entry, want) in [
            ("*", Some(true)),
            ("1.*", Some(true)),
            ("1*", Some(true)),
            ("1.5*", Some(true)),
            ("1.5.*", Some(true)),
            ("1.5", Some(true)),
            ("1.5.6", Some(true)),
            ("1.5.5", Some(false)),
            ("1.4.*", Some(false)),
            ("2.*", Some(false)),
            (">=1.5", Some(true)),
            (">1.5.6", Some(false)),
            ("<1.6", Some(true)),
            ("1.4-1.5", Some(true)),
            ("1.4-1.4.*", Some(false)),
            ("1.4, 1.5.*", Some(true)),
            ("bogus", None),
            ("1.5.*, bogus", None),
            ("", None),
        ] {
            assert_eq!(supports_version_matches(entry, &game), want, "{entry:?}");
        }
        assert_eq!(parse_game_version("v1.5"), Some(vec![1, 5]));
        assert_eq!(parse_game_version("1.5*"), None);
        let ok = vec!["1.5*".to_owned()];
        let old = vec!["1.4.*".to_owned()];
        let bad = vec!["soon".to_owned()];
        let report = check_mods_support(
            [
                ("Good", "good", ok.as_slice()),
                ("Old", "old", old.as_slice()),
                ("Bad", "bad", bad.as_slice()),
                ("None", "none", [].as_slice()),
            ],
            &game,
        );
        assert_eq!(report.ok, ["Good (good)"]);
        assert_eq!(report.unsupported.len(), 1);
        assert_eq!(report.unparseable.len(), 2);
    }

    #[test]
    fn mod_order_non_utf8_is_not_truncated() {
        let dir = temp("mod-order-utf8");
        std::fs::write(dir.join("mod_order.txt"), [0xE9, b'\n']).unwrap();
        enable_in_mod_order(&dir, "new_mod").unwrap_err();
        write_mod_order(&dir, &["new_mod".into()]).unwrap_err();
        assert_eq!(
            std::fs::read(dir.join("mod_order.txt")).unwrap(),
            [0xE9, b'\n']
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loadouts_round_trip() {
        let dir = temp("loadouts");
        let path = dir.join("loadouts.properties");
        let mut l = Loadouts::new();
        assert!(l.add(LoadoutSlot::Save1, "mod one"));
        assert!(!l.add(LoadoutSlot::Save1, "mod one"));
        l.add(LoadoutSlot::Save1, "mod_two");
        assert!(l.move_by(LoadoutSlot::Save1, "mod_two", -1));
        l.save(&path).unwrap();
        let back = Loadouts::load(&path);
        assert_eq!(back.get(LoadoutSlot::Save1), ["mod_two", "mod one"]);
        let order = write_mod_order(&dir, &["a".into(), "b".into()]).unwrap();
        assert_eq!(std::fs::read_to_string(&order).unwrap(), "a\nb\n");
        // comments and non-loadout entries survive an apply
        std::fs::write(&order, "# my order\nworkshop_mod\na\n").unwrap();
        write_mod_order(&dir, &["b".into(), "a".into()]).unwrap();
        assert_eq!(
            std::fs::read_to_string(&order).unwrap(),
            "# my order\nb\na\nworkshop_mod\n"
        );
        assert!(dir.join("mod_order.txt.bak").exists());
        // install enables only when the file exists
        enable_in_mod_order(&dir, "new_mod").unwrap();
        assert!(std::fs::read_to_string(&order)
            .unwrap()
            .ends_with("new_mod\n"));
        // empty loadout = alphabetical = no file
        write_mod_order(&dir, &[]).unwrap();
        assert!(!order.exists());
        enable_in_mod_order(&dir, "x").unwrap();
        assert!(!order.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trash_and_backup_and_starting() {
        let dir = temp("trash");
        let mods = dir.join("Mods");
        let mod_dir = mods.join("my_mod");
        std::fs::create_dir_all(mod_dir.join("Data/_stage")).unwrap();
        std::fs::write(mod_dir.join("mod.manifest"), "<kcd_mod/>").unwrap();
        std::fs::write(mod_dir.join("Data/my_mod.pak"), "pak").unwrap();
        std::fs::write(mod_dir.join("Data/_stage/x.pak"), "stage").unwrap();
        std::fs::create_dir_all(mod_dir.join("Data/_STAGE")).unwrap();
        std::fs::write(mod_dir.join("Data/_STAGE/y.pak"), "stage").unwrap();
        // Shipped pak whose name merely contains _stage.
        std::fs::write(mod_dir.join("Data/x_stage.pak"), "pak").unwrap();
        let backups = dir.join("Backups");
        let made = export_backup(&mod_dir, &backups, "../../evil", 5)
            .unwrap()
            .unwrap();
        assert!(made.join("mod.manifest").exists());
        assert!(made.join("Data/my_mod.pak").exists());
        assert!(!made.join("Data/_stage/x.pak").exists());
        assert!(!made.join("Data/_STAGE/y.pak").exists());
        assert!(made.join("Data/x_stage.pak").exists());
        assert!(made.starts_with(&backups));
        starting_inventory_write(&mod_dir, &["sword".into(), "apple".into(), "sword".into()])
            .unwrap();
        assert_eq!(starting_inventory_read(&mod_dir), ["apple", "sword"]);
        let xml = starting_inventory_xml(&["b".into(), "a".into()]).unwrap();
        assert!(xml.contains("inventory_player_henry"));
        let trash = dir.join("Trash");
        let moved = trash_move(&mods, &mod_dir, &trash).unwrap();
        assert!(!mod_dir.exists());
        assert_eq!(trash_original_name(&moved), "my_mod");
        trash_restore(&moved, &mods).unwrap();
        assert!(mod_dir.exists());
        // refuses nested / outside
        trash_move(&mods, &mod_dir.join("Data"), &trash).unwrap_err();
        trash_move(&mods, &dir, &trash).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn trash_symlink_refused() {
        use std::os::unix::fs::symlink;
        let dir = temp("trash-symlink");
        let mods = dir.join("Mods");
        let outside = dir.join("outside");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        // A symlinked mod folder cannot be trashed, and a
        // symlinked Trash entry cannot be restored into Mods/.
        symlink(&outside, mods.join("evil_mod")).unwrap();
        let trash = dir.join("Trash");
        trash_move(&mods, &mods.join("evil_mod"), &trash).unwrap_err();
        std::fs::create_dir_all(&trash).unwrap();
        symlink(&outside, trash.join("evil_mod_20260101-000000")).unwrap();
        trash_restore(&trash.join("evil_mod_20260101-000000"), &mods).unwrap_err();
        assert!(trash_list(&trash).is_empty(), "link not listed as a folder");
        assert_eq!(
            std::fs::read_to_string(outside.join("secret.txt")).unwrap(),
            "secret"
        );
        // Inner symlink: rename-based trash keeps the link as a
        // link inside Trash; deleting the trash entry unlinks it
        // without touching the target.
        let mod_dir = mods.join("my_mod");
        std::fs::create_dir_all(&mod_dir).unwrap();
        symlink(outside.join("secret.txt"), mod_dir.join("link.txt")).unwrap();
        let moved = trash_move(&mods, &mod_dir, &trash).unwrap();
        assert!(moved
            .join("link.txt")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink());
        crate::pak::delete_recursively(&moved).unwrap();
        assert!(outside.join("secret.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn backup_through_symlinked_root_refused() {
        use std::os::unix::fs::symlink;
        let dir = temp("backup-symlink");
        let mod_dir = dir.join("Mods/my_mod");
        std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
        std::fs::write(mod_dir.join("Data/data.pak"), b"pak").unwrap();
        let outside = dir.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let backups = dir.join("Backups");
        std::fs::create_dir_all(&backups).unwrap();
        symlink(&outside, backups.join("my_mod")).unwrap();
        export_backup(&mod_dir, &backups, "my_mod", 5).unwrap_err();
        // Nothing was copied through the link.
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validators() {
        let dir = temp("validators");
        assert_eq!(game_dir_problems(dir.to_str().unwrap()).len(), 3);
        std::fs::create_dir_all(dir.join("Data")).unwrap();
        std::fs::create_dir_all(dir.join("Localization")).unwrap();
        assert_eq!(
            game_dir_problems(dir.to_str().unwrap()),
            ["ui_gamedir_no_tables"]
        );
        std::fs::write(dir.join("Data/Tables.pak"), "x").unwrap();
        assert!(game_dir_problems(dir.to_str().unwrap()).is_empty());
        assert_eq!(
            author_name_problem(" Henry ").as_deref(),
            Some("ui_name_henry")
        );
        assert_eq!(
            author_name_problem("xRadzigx").as_deref(),
            Some("ui_name_radzig")
        );
        assert!(author_name_problem("nukuhack").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
