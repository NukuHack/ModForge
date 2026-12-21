//! Append-only log file users can attach to bug reports.
//!
//! Lives next to the user config (`modforge.log` in the config dir).
//! One line per event: UTC timestamp, level, message. Each session
//! starts with a header (version, OS/arch) so a pasted log says what
//! produced it. The file is capped: past [`MAX_LOG_BYTES`] it is cut
//! back to the newest [`KEEP_LOG_BYTES`], so it cannot grow forever.
//!
//! Messages are scrubbed before writing: the home directory becomes
//! `~` and user-name path components (`/home/<name>/`, `C:\\Users\\<name>\\`,
//! `/Users/<name>/`) become `<user>`, so attaching the log to a bug
//! report does not leak the account name or home layout.
//!
//! Logging must never break the app: every failure here is swallowed.

use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

/// Rotate (cut back) once the log grows past this.
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;
/// How much of the newest log survives a cut-back.
pub const KEEP_LOG_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    const fn as_str(self) -> &'static str {
        match self {
            LogLevel::Info => "info",
            LogLevel::Warn => "warn",
            LogLevel::Error => "error",
        }
    }
}

/// Handle to the log file. Cheap to construct; each append opens,
/// writes one line and closes, so a crash loses at most the event
/// being written and no lock is held between events.
#[derive(Debug, Clone)]
pub struct LogFile {
    path: PathBuf,
    max_bytes: u64,
    keep_bytes: u64,
}

impl LogFile {
    /// The log in the app config dir, beside `userconfig.json` and
    /// `item-history.txt`.
    #[must_use]
    pub fn in_config_dir(config_dir: &Path) -> LogFile {
        LogFile::at(config_dir.join("modforge.log"))
    }

    #[must_use]
    pub const fn at(path: PathBuf) -> LogFile {
        LogFile {
            path,
            max_bytes: MAX_LOG_BYTES,
            keep_bytes: KEEP_LOG_BYTES,
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Start a session: cut the file back if it is over the cap,
    /// then write the header line identifying this run.
    pub fn session_header(&self, version: &str) {
        self.cut_back_if_needed();
        self.append(
            LogLevel::Info,
            &format!(
                "--- ModForge {version} session start ({}/{}) ---",
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
        );
    }

    pub fn info(&self, message: &str) {
        self.append(LogLevel::Info, message);
    }

    pub fn warn(&self, message: &str) {
        self.append(LogLevel::Warn, message);
    }

    pub fn error(&self, message: &str) {
        self.append(LogLevel::Error, message);
    }

    /// Append one event. Multi-line messages keep their lines, with
    /// continuation lines indented so each event stays greppable by
    /// its timestamped first line. All I/O errors are swallowed.
    pub fn append(&self, level: LogLevel, message: &str) {
        // Enforce the cap during long sessions too, not only at
        // session start.
        self.cut_back_if_needed();
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        else {
            return;
        };
        let mut line = format!("{} [{}] ", crate::util::datetime_string(), level.as_str());
        let message = scrub_paths(message, &crate::paths::home_dir());
        for (i, part) in message.lines().enumerate() {
            if i > 0 {
                line.push_str("\n    ");
            }
            line.push_str(part);
        }
        line.push('\n');
        let _ = file.write_all(line.as_bytes());
    }

    /// If the log is over the cap, rewrite it keeping only the
    /// newest `keep_bytes`, aligned to a line boundary. Best effort:
    /// any failure leaves the file as it was.
    fn cut_back_if_needed(&self) {
        let Ok(meta) = std::fs::metadata(&self.path) else {
            return;
        };
        if meta.len() <= self.max_bytes {
            return;
        }
        // Read only the tail we might keep (plus a line of slack),
        // so a pre-existing huge log is not loaded whole.
        let keep = usize::try_from(self.keep_bytes).unwrap_or(usize::MAX);
        let read_from = meta
            .len()
            .saturating_sub(self.keep_bytes.saturating_add(4096));
        let Ok(mut file) = std::fs::File::open(&self.path) else {
            return;
        };
        if file.seek(SeekFrom::Start(read_from)).is_err() {
            return;
        }
        let tail_len = usize::try_from(meta.len() - read_from).unwrap_or(usize::MAX);
        let mut bytes = vec![0u8; tail_len];
        if file.read_exact(&mut bytes).is_err() {
            return;
        }
        let start = bytes.len().saturating_sub(keep);
        // Align to the next line start so no half-line survives.
        let start = bytes[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |i| start + i + 1);
        let mut out = format!(
            "{} [info] --- log cut back (was {} bytes) ---\n",
            crate::util::datetime_string(),
            meta.len()
        )
        .into_bytes();
        out.extend_from_slice(&bytes[start..]);
        let _ = crate::util::write_atomic(&self.path, &out);
    }
}

/// Scrub home/user path components from a log message: the exact
/// home dir (either separator) becomes `~`, and any remaining
/// `/home/<name>/`, `/Users/<name>/` or `X:\Users\<name>\` (also
/// forward-slash form) has the name replaced with `<user>`.
/// Paths outside a home directory are left alone.
#[must_use]
pub fn scrub_paths(message: &str, home: &Path) -> String {
    let mut out = message.to_owned();
    let home_str = home.to_string_lossy();
    let home_str = home_str.trim_end_matches(['/', '\\']);
    if home_str.len() > 1 {
        out = replace_home(&out, home_str);
        let flipped: String = home_str
            .chars()
            .map(|c| match c {
                '/' => '\\',
                '\\' => '/',
                c => c,
            })
            .collect();
        if flipped != home_str {
            out = replace_home(&out, &flipped);
        }
    }
    for marker in ["/home/", "/Users/", "\\Users\\", "/Users\\", "\\Users/"] {
        out = scrub_user_component(&out, marker);
    }
    out
}

/// Replace `home` with `~` only at a path boundary: the old
/// plain `replace` turned `/home/alice2/...` into `~/2/...`
/// when home was `/home/alice` — mangling the path and
/// still leaking that another account exists there.
fn replace_home(text: &str, home: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(home) {
        let after = &rest[pos + home.len()..];
        let boundary = after
            .chars()
            .next()
            .is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '.' | '_' | '-')));
        out.push_str(&rest[..pos]);
        if boundary {
            out.push('~');
        } else {
            out.push_str(home);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// First ASCII-case-insensitive occurrence of `marker`
/// (Windows paths arrive as `c:\\users\\...` as often as
/// `C:\\Users\\...`; the marker list is all-ASCII, so a
/// byte match is always on char boundaries).
fn find_ignore_ascii_case(text: &str, marker: &str) -> Option<usize> {
    text.as_bytes()
        .windows(marker.len())
        .position(|w| w.eq_ignore_ascii_case(marker.as_bytes()))
}

/// Replace the path component after each `marker` occurrence
/// with `<user>`: the component ends at the next separator,
/// a prose delimiter, or end of text (so a trailing
/// `/home/bob` scrubs too, not only `/home/bob/...`).
/// Components containing spaces/quotes are prose, not paths.
fn scrub_user_component(text: &str, marker: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = find_ignore_ascii_case(rest, marker) {
        let (before, after) = rest.split_at(pos + marker.len());
        out.push_str(before);
        let end = after
            .find(['/', '\\', ' ', '"', '\'', ':', ';', ',', ')', '\n'])
            .unwrap_or(after.len());
        let component = &after[..end];
        if !component.is_empty() && !component.eq_ignore_ascii_case("<user>") {
            out.push_str("<user>");
            rest = &after[end..];
        } else {
            // No user component here; emit one char and rescan.
            let mut chars = after.chars();
            if let Some(c) = chars.next() {
                out.push(c);
                rest = chars.as_str();
            } else {
                rest = after;
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests;
