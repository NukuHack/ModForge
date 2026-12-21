//! Best-effort recovery dump of unsaved editor state.
//!
//! The GUI registers a text snapshot of its dirty editors into a
//! shared slot (throttled, only while something is dirty). The
//! panic hook dumps the slot to a timestamped file in the config
//! dir, so a crash does not take unsaved work with it. On the next
//! start the GUI points the user at the file; nothing is ever
//! auto-applied.
//!
//! Everything here is best effort and must never panic: it runs
//! from the panic hook, while already unwinding.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The latest dirty-editor snapshot registered by the GUI, if any.
static SLOT: Mutex<Option<String>> = Mutex::new(None);

/// Register (or clear, with `None`/empty) the recovery snapshot.
/// Called by the GUI on a throttle while editors are dirty, and
/// cleared once everything is saved/discarded.
pub fn set_recovery_snapshot(snapshot: Option<String>) {
    if let Ok(mut slot) = SLOT.lock() {
        *slot = snapshot.filter(|s| !s.trim().is_empty());
    }
}

/// Dump the registered snapshot to `recovery-<timestamp>.txt` in
/// `config_dir`, returning the path written. `None` when there is
/// no snapshot or the write fails. The slot is cleared either way
/// so a second panic does not dump the same state again.
pub fn dump_recovery(config_dir: &Path) -> Option<PathBuf> {
    // try_lock, not lock: this runs from the panic hook, and if the
    // panicking thread somehow holds the slot lock, blocking here
    // would hang the crash instead of reporting it.
    let snapshot = SLOT.try_lock().ok()?.take()?;
    let stamp = crate::util::timestamp(crate::util::TimestampPrecision::Millis);
    let path = config_dir.join(format!("recovery-{stamp}.txt"));
    let header = format!(
        "ModForge recovery dump ({})\n\
         Unsaved editor state at crash time. Nothing was auto-applied;\n\
         copy what you need back into the editor by hand.\n\n",
        crate::util::datetime_string()
    );
    crate::util::write_atomic(&path, format!("{header}{snapshot}").as_bytes()).ok()?;
    prune_recovery_files(config_dir);
    Some(path)
}

/// Keep only the newest few recovery dumps; they can contain
/// unsaved mod text and must not pile up forever.
fn prune_recovery_files(config_dir: &Path) {
    let files = recovery_files(config_dir);
    if files.len() > 5 {
        for old in &files[..files.len() - 5] {
            let _ = std::fs::remove_file(old); // best effort prune
        }
    }
}

/// `recovery-<yyyyMMdd-HHmmss-mmm>.txt`, the exact shape
/// [`dump_recovery`] writes. Anything else starting
/// `recovery-` is the user's file: listing it here would
/// point them at it as a crash dump and pruning would
/// delete it.
fn is_recovery_dump_name(name: &str) -> bool {
    let Some(stamp) = name
        .strip_prefix("recovery-")
        .and_then(|n| n.strip_suffix(".txt"))
    else {
        return false;
    };
    // 8 digits, '-', 6 digits, '-', 3 digits.
    stamp.len() == 19
        && stamp.bytes().enumerate().all(|(i, b)| {
            if i == 8 || i == 15 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

/// Existing recovery dumps in `config_dir`, oldest first (the
/// timestamped names sort chronologically).
#[must_use]
pub fn recovery_files(config_dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(config_dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(is_recovery_dump_name)
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

#[cfg(test)]
mod tests;
