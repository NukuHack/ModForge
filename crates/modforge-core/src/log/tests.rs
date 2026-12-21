//! Tests for `log` (split out of `log.rs` for readability).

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
