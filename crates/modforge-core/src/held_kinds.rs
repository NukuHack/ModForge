//! Browser kind collectors from held bytes: after a full
//! load, deleting the mod folder must not empty the
//! Files/Textures/Materials/Adb/Audio/Scripts kinds.
//! Each `merge_held_*` takes the disk collector's rows
//! plus a [`HeldSnapshot`] (held loose files + carried
//! pak entries, bytes shared) and appends rows for dests
//! disk no longer has. Disk rows always win: a present
//! file/entry is never duplicated or shadowed by its
//! held copy, so precedence is the disk one whenever the
//! folder exists.

use crate::audio::{is_listed_audio, CollectedAudio};
use crate::model::{CarriedEntry, HeldLooseFile, ModData};
use std::collections::HashSet;
use std::sync::Arc;

/// Held content of one full-loaded mod, cloned cheaply
/// (bytes are `Arc`-shared) for a collector worker.
#[derive(Debug, Clone, Default)]
pub struct HeldSnapshot {
    pub held_loose: Vec<HeldLooseFile>,
    pub carried: Vec<CarriedEntry>,
}

impl HeldSnapshot {
    #[must_use]
    pub fn of(mod_data: &ModData) -> Self {
        Self {
            held_loose: mod_data.held_loose.clone(),
            carried: mod_data.carried.clone(),
        }
    }
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.held_loose.is_empty() && self.carried.is_empty()
    }
}

/// One held candidate normalized per kind: display
/// source, inner path, bytes, and whether it was loose
/// (loose semantics) or a pak entry.
struct HeldRow {
    source: String,
    inner: String,
    data: Arc<[u8]>,
    loose: bool,
}

/// Held rows under `top` (`Data`/`Localization`/root
/// `""`), loose first so loose wins a dest both hold.
/// Inner is below the top folder (the whole dest for
/// root files).
fn held_rows(snap: &HeldSnapshot, top: &str) -> Vec<HeldRow> {
    let mut rows = Vec::new();
    for held in &snap.held_loose {
        if held.top() == top {
            rows.push(HeldRow {
                source: "loose (held)".to_owned(),
                inner: held.inner().to_owned(),
                data: Arc::clone(&held.data),
                loose: true,
            });
        }
    }
    for entry in &snap.carried {
        if entry.top() == top {
            rows.push(HeldRow {
                source: entry.origin.clone().unwrap_or_else(|| "held".to_owned()),
                inner: entry.inner().to_owned(),
                data: Arc::clone(&entry.data),
                loose: false,
            });
        }
    }
    rows
}

fn key(source: &str, inner: &str) -> String {
    format!("{source}\0{inner}").to_lowercase()
}

/// Files/Textures index rows from held bytes. Inner
/// shapes mirror `collect_file_index` on a mod folder:
/// Data files inner-relative to `Data/`, Localization
/// and root files keep their mod-relative path.
#[must_use]
pub fn merge_held_files(
    mut entries: Vec<crate::files::IndexedFile>,
    snap: &HeldSnapshot,
) -> Vec<crate::files::IndexedFile> {
    if snap.is_empty() {
        return entries;
    }
    let mut seen: HashSet<String> = entries
        .iter()
        .map(|entry| {
            if entry.loose.is_some() {
                key("loose", &entry.inner)
            } else {
                key(&entry.source, &entry.inner)
            }
        })
        .collect();
    for top in ["Data", "Localization", ""] {
        for row in held_rows(snap, top) {
            // Disk shapes: Data loose/pak rows are inner-
            // relative, Localization loose keeps its mod-
            // relative path, Localization pak entries are
            // entry-relative (source names the pak).
            let inner = if top == "Localization" && row.loose {
                format!("{top}/{}", row.inner)
            } else {
                row.inner.clone()
            };
            let dedupe = if row.loose {
                key("loose", &inner)
            } else {
                key(&row.source, &inner)
            };
            if seen.insert(dedupe) {
                entries.push(crate::files::IndexedFile::from_held(
                    row.source, inner, row.data,
                ));
            }
        }
    }
    entries
}

/// Materials rows from held bytes (`.mtl` under Data).
#[must_use]
pub fn merge_held_materials(
    mut entries: Vec<crate::material::CollectedMaterial>,
    snap: &HeldSnapshot,
) -> (Vec<crate::material::CollectedMaterial>, usize) {
    let mut skipped = 0usize;
    if snap.is_empty() {
        return (entries, skipped);
    }
    let mut seen: HashSet<String> = entries
        .iter()
        .map(|entry| {
            if entry.loose.is_some() {
                key("loose", &entry.inner)
            } else {
                key(&entry.source, &entry.inner)
            }
        })
        .collect();
    for row in held_rows(snap, "Data") {
        if !crate::util::ends_with_ignore_case(&row.inner, ".mtl") {
            continue;
        }
        let dedupe = if row.loose {
            key("loose", &row.inner)
        } else {
            key(&row.source, &row.inner)
        };
        if !seen.insert(dedupe) {
            continue;
        }
        let Some(file) = crate::material::MaterialFile::parse(&row.data) else {
            skipped += 1;
            continue;
        };
        entries.push(crate::material::CollectedMaterial {
            inner: row.inner,
            source: if row.loose {
                "loose (held)".to_owned()
            } else {
                row.source
            },
            loose: None,
            pak: None,
            size: row.data.len() as u64,
            held: Some(row.data.clone()),
            lossy: if file.preserves_trivia() {
                Vec::new()
            } else {
                crate::xml::lossy_warnings(&row.data)
            },
            file,
        });
    }
    entries.sort_by(|a, b| {
        crate::util::cmp_ignore_ascii_case(&a.source, &b.source)
            .then_with(|| crate::util::cmp_ignore_ascii_case(&a.inner, &b.inner))
    });
    (entries, skipped)
}

/// Adb rows from held bytes (`.adb` under Data).
#[must_use]
pub fn merge_held_adbs(
    mut entries: Vec<crate::adb::CollectedAdb>,
    snap: &HeldSnapshot,
) -> (Vec<crate::adb::CollectedAdb>, usize) {
    let mut skipped = 0usize;
    if snap.is_empty() {
        return (entries, skipped);
    }
    let mut seen: HashSet<String> = entries
        .iter()
        .map(|entry| {
            if entry.loose.is_some() {
                key("loose", &entry.inner)
            } else {
                key(&entry.source, &entry.inner)
            }
        })
        .collect();
    for row in held_rows(snap, "Data") {
        if !crate::util::ends_with_ignore_case(&row.inner, ".adb") {
            continue;
        }
        let dedupe = if row.loose {
            key("loose", &row.inner)
        } else {
            key(&row.source, &row.inner)
        };
        if !seen.insert(dedupe) {
            continue;
        }
        let Some(db) = crate::adb::AnimDb::parse(&row.data) else {
            skipped += 1;
            continue;
        };
        entries.push(crate::adb::CollectedAdb {
            inner: row.inner,
            source: if row.loose {
                "loose (held)".to_owned()
            } else {
                row.source
            },
            loose: None,
            pak: None,
            size: row.data.len() as u64,
            held: Some(row.data.clone()),
            lossy: if db.preserves_trivia() {
                Vec::new()
            } else {
                crate::xml::lossy_warnings(&row.data)
            },
            db,
        });
    }
    entries.sort_by(|a, b| {
        crate::util::cmp_ignore_ascii_case(&a.source, &b.source)
            .then_with(|| crate::util::cmp_ignore_ascii_case(&a.inner, &b.inner))
    });
    (entries, skipped)
}

/// Audio rows from held bytes (Data + Localization).
/// Inner shapes mirror `collect_audio` on a mod folder:
/// loose rows keep the mod-relative path, Localization
/// pak entries carry the `Localization/` prefix.
#[must_use]
pub fn merge_held_audio(
    mut entries: Vec<CollectedAudio>,
    snap: &HeldSnapshot,
) -> Vec<CollectedAudio> {
    if snap.is_empty() {
        return entries;
    }
    let mut seen: HashSet<String> = entries
        .iter()
        .map(|entry| {
            if entry.loose.is_some() {
                key("loose", &entry.inner)
            } else {
                key(&entry.source, &entry.inner)
            }
        })
        .collect();
    for top in ["Data", "Localization"] {
        for row in held_rows(snap, top) {
            if !is_listed_audio(&row.inner) {
                continue;
            }
            let localization = top == "Localization";
            let inner = if row.loose {
                format!("{top}/{}", row.inner)
            } else if localization {
                format!("Localization/{}", row.inner)
            } else {
                row.inner.clone()
            };
            let dedupe = if row.loose {
                key("loose", &inner)
            } else {
                key(&row.source, &inner)
            };
            if seen.insert(dedupe) {
                entries.push(CollectedAudio {
                    inner,
                    source: if row.loose { String::new() } else { row.source },
                    pak: None,
                    loose: None,
                    size: row.data.len() as u64,
                    localization,
                    held: Some(row.data),
                });
            }
        }
    }
    entries.sort_by(|a, b| {
        crate::util::cmp_ignore_ascii_case(&a.source, &b.source)
            .then_with(|| crate::util::cmp_ignore_ascii_case(&a.inner, &b.inner))
    });
    entries
}

/// Script rows from held bytes (`.lua` under Data).
/// Loose wins a duplicate inner, like `collect_scripts`.
#[must_use]
pub fn merge_held_scripts(
    mut entries: Vec<crate::lua::LuaScript>,
    snap: &HeldSnapshot,
) -> Vec<crate::lua::LuaScript> {
    if snap.is_empty() {
        return entries;
    }
    let mut seen: HashSet<String> = entries
        .iter()
        .map(|entry| entry.inner.to_lowercase())
        .collect();
    for row in held_rows(snap, "Data") {
        if !crate::util::ends_with_ignore_case(&row.inner, ".lua") {
            continue;
        }
        if seen.insert(row.inner.to_lowercase()) {
            entries.push(crate::lua::LuaScript {
                inner: row.inner,
                loose: None,
                pak: None,
                held: Some(row.data),
            });
        }
    }
    entries.sort_by(|a, b| crate::util::cmp_ignore_ascii_case(&a.inner, &b.inner));
    entries
}

/// Entity rows from held bytes (`.ent` under Data).
/// Loose wins a duplicate inner, like `collect_entities`.
#[must_use]
pub fn merge_held_entities(
    mut entries: Vec<crate::entities::EntityDef>,
    snap: &HeldSnapshot,
) -> Vec<crate::entities::EntityDef> {
    if snap.is_empty() {
        return entries;
    }
    let mut seen: HashSet<String> = entries
        .iter()
        .map(|entry| entry.inner.to_lowercase())
        .collect();
    for row in held_rows(snap, "Data") {
        if !crate::util::ends_with_ignore_case(&row.inner, ".ent") {
            continue;
        }
        if !seen.insert(row.inner.to_lowercase()) {
            continue;
        }
        let text = String::from_utf8_lossy(&row.data);
        if let Some(def) = crate::entities::EntityDef::parse(&text, row.inner, None, None) {
            entries.push(def);
        }
    }
    entries.sort_by_cached_key(|entry| entry.name.to_lowercase());
    entries
}
