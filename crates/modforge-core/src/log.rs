//! Append-only log file users can attach to bug reports.
//!
//! Lives next to the user config (`modforge.log` in the config dir).
//! One line per event: UTC timestamp, level, message. Each session
//! starts with a header (version, OS/arch) so a pasted log says what
//! produced it. The file is capped: past [`MAX_LOG_BYTES`] it is cut
//! back to the newest [`KEEP_LOG_BYTES`], so it cannot grow forever.
//!
//! Logging must never break the app: every failure here is swallowed.

use std::io::Write as _;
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
        let Ok(bytes) = std::fs::read(&self.path) else {
            return;
        };
        let keep = usize::try_from(self.keep_bytes).unwrap_or(usize::MAX);
        let start = bytes.len().saturating_sub(keep);
        // Align to the next line start so no half-line survives.
        let start = bytes[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |i| start + i + 1);
        let mut out = format!(
            "{} [info] --- log cut back (was {} bytes) ---\n",
            crate::util::datetime_string(),
            bytes.len()
        )
        .into_bytes();
        out.extend_from_slice(&bytes[start..]);
        let _ = crate::util::write_atomic(&self.path, &out);
    }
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
        assert!(std::fs::metadata(log.path()).unwrap().len() > 1000);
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
