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
mod tests {
    use super::*;

    fn log_in(dir: &Path) -> LogFile {
        LogFile::in_config_dir(dir)
    }

    #[test]
    fn append_and_header() {
        let dir = crate::util::temp_dir("log-append");
        let log = log_in(&dir);
        assert_eq!(log.path(), dir.join("modforge.log").as_path());
        log.session_header("9.9.9");
        log.info("hello");
        log.warn("careful\nsecond line");
        log.error("boom");
        let text = std::fs::read_to_string(log.path()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 5, "{text}");
        assert!(
            lines[0].contains("[info] --- ModForge 9.9.9 session start ("),
            "{text}"
        );
        assert!(lines[0].contains(std::env::consts::OS), "{text}");
        assert!(lines[1].ends_with("[info] hello"), "{text}");
        assert!(lines[2].ends_with("[warn] careful"), "{text}");
        assert_eq!(lines[3], "    second line");
        assert!(lines[4].ends_with("[error] boom"), "{text}");
        // Timestamp prefix: yyyy-MM-dd HH:mm:ss
        assert_eq!(&lines[1][4..5], "-");
        assert_eq!(&lines[1][13..14], ":");
    }

    #[test]
    fn append_creates_config_dir() {
        let dir = crate::util::temp_dir("log-mkdir").join("nested/deeper");
        let log = log_in(&dir);
        log.info("first");
        assert!(log.path().is_file());
    }

    #[test]
    fn cap_cuts_back_to_newest_lines() {
        let dir = crate::util::temp_dir("log-cap");
        let mut log = log_in(&dir);
        log.max_bytes = 1000;
        log.keep_bytes = 300;
        for i in 0..100 {
            log.info(&format!("event {i:03} padding padding"));
        }
        // Cap is enforced on append, not only at session start.
        assert!(std::fs::metadata(log.path()).unwrap().len() <= 1100);
        log.session_header("9.9.9");
        let text = std::fs::read_to_string(log.path()).unwrap();
        assert!(text.len() < 1000, "cut back: {} bytes", text.len());
        assert!(text.contains("log cut back"), "{text}");
        assert!(text.contains("event 099"), "newest kept: {text}");
        assert!(!text.contains("event 000"), "oldest dropped: {text}");
        assert!(text.contains("session start"), "{text}");
        // No half-line at the cut: every line is a log line or header.
        for line in text.lines() {
            assert!(
                line.contains("[info]") || line.starts_with("    "),
                "half line survived: {line:?}"
            );
        }
    }

    #[test]
    fn scrub_home_and_user_components() {
        let home = Path::new("/home/alice");
        assert_eq!(
            scrub_paths("saved /home/alice/Mods/x.pak ok", home),
            "saved ~/Mods/x.pak ok"
        );
        assert_eq!(
            scrub_paths(r"saved \home\alice\Mods\x.pak", home),
            r"saved ~\Mods\x.pak"
        );
        // Other users / other machines' paths in pasted errors.
        assert_eq!(
            scrub_paths("at /home/bob/game/Data and /Users/carol/game", home),
            "at /home/<user>/game/Data and /Users/<user>/game"
        );
        assert_eq!(
            scrub_paths(r"at C:\Users\dave\game and C:/Users/erin/game", home),
            r"at C:\Users\<user>\game and C:/Users/<user>/game"
        );
        // Windows home with backslashes, message with forward ones.
        assert_eq!(
            scrub_paths("at C:/Users/frank/game", Path::new(r"C:\Users\frank")),
            "at ~/game"
        );
        // Not paths: left alone.
        assert_eq!(
            scrub_paths("home/away, /home alone", home),
            "home/away, /home alone"
        );
        assert_eq!(
            scrub_paths("D:/Games/KCD2/Data", home),
            "D:/Games/KCD2/Data"
        );
        assert_eq!(
            scrub_paths("already /home/<user>/x", home),
            "already /home/<user>/x"
        );
        // Home is a prefix of another account: boundary
        // check keeps the path intact for the marker scrub
        // instead of mangling it to ~/2/...
        assert_eq!(
            scrub_paths("at /home/alice2/game", home),
            "at /home/<user>/game"
        );
        // Lowercase Windows paths and a trailing user
        // component with no separator after it.
        assert_eq!(
            scrub_paths(r"at c:\users\dave\game", home),
            r"at c:\users\<user>\game"
        );
        assert_eq!(
            scrub_paths("home is /home/bob", home),
            "home is /home/<user>"
        );
        assert_eq!(
            scrub_paths("in /Users/carol (mac)", home),
            "in /Users/<user> (mac)"
        );
    }

    #[test]
    fn append_scrubs_home_path() {
        let dir = crate::util::temp_dir("log-scrub");
        let log = log_in(&dir);
        let home = crate::paths::home_dir();
        if home.as_os_str().is_empty() {
            return;
        }
        log.info(&format!("wrote {}/Mods/x.pak", home.display()));
        let text = std::fs::read_to_string(log.path()).unwrap();
        assert!(text.contains("~/Mods/x.pak"), "{text}");
        assert!(
            !text.contains(&home.to_string_lossy().into_owned()),
            "{text}"
        );
    }

    #[test]
    fn unwritable_path_never_panics() {
        // Parent is a file, so create_dir_all/open both fail.
        let dir = crate::util::temp_dir("log-unwritable");
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let log = LogFile::at(blocker.join("modforge.log"));
        log.session_header("9.9.9");
        log.error("still fine");
    }
}
