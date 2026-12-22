//! Tests for `props` (split out of `props.rs` for readability).

use super::*;

#[test]
fn java_round_trip() {
    let mut p = Properties::default();
    p.set("Savefile 1", "mod_one\nmod two");
    p.set("whitelist", "[Local] A\n[Workshop] B");
    p.set("lookupWorkshopNames", "true");
    let text = p.store("test");
    assert!(text.contains("Savefile\\ 1=mod_one\\nmod two"), "{text}");
    assert_eq!(Properties::parse(&text).unwrap(), p);
}

#[test]
fn version_written_and_tolerated() {
    // Written first, lifted out of the map on read.
    let mut p = Properties::default();
    p.set("enabled", "true");
    let text = p.store("test");
    assert!(text.contains("\nversion=1\n"), "{text}");
    let back = Properties::parse(&text).unwrap();
    assert_eq!(back, p);
    assert_eq!(back.version, 1);
    assert_eq!(back.get("version"), None);
    // Old file without version: reads fine, version 0, and
    // the next save stamps version=1.
    let old = Properties::parse("enabled=false\n").unwrap();
    assert_eq!(old.version, 0);
    assert_eq!(old.get("enabled"), Some("false"));
    assert!(old.store("t").contains("version=1"));
    // Newer version: best-effort read, keys kept.
    let newer = Properties::parse("version=99\nenabled=true\nfutureKey=x\n").unwrap();
    assert_eq!(newer.version, 99);
    assert_eq!(newer.get("enabled"), Some("true"));
    assert_eq!(newer.get("futureKey"), Some("x"));
    // Garbage version counts as missing, not corrupt.
    assert_eq!(Properties::parse("version=abc\na=1\n").unwrap().version, 0);
}

#[test]
fn java_reading() {
    let p = Properties::parse("#c\n! also\na=1\nb: 2\nc 3\nd\\ e = x\\u0041\\\n  y\nbad").unwrap();
    assert_eq!(p.get("a"), Some("1"));
    assert_eq!(p.get("b"), Some("2"));
    assert_eq!(p.get("c"), Some("3"));
    assert_eq!(p.get("d e"), Some("xAy"));
    assert_eq!(p.get("bad"), Some(""));
    assert!(Properties::parse("a=\\u12zz").is_none());
}

#[test]
fn replace_file_recovers_stale_aside() {
    let dir = crate::util::temp_dir("replace");
    let target = dir.join("config.properties");
    let aside = dir.join("config.properties.modforge-bak-0123456789ab.tmp");
    let tmp = dir.join("new.tmp");
    // Crash window: old file moved aside, new never landed,
    // target missing. Next replace restores the aside first,
    // then overwrites it with the new content.
    std::fs::write(&aside, "old").unwrap();
    std::fs::write(&tmp, "new").unwrap();
    replace_file(&tmp, &target).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
    assert!(!aside.exists());
    // Stale aside next to a live target is removed, target kept
    // until the new file replaces it.
    std::fs::write(&aside, "stale").unwrap();
    std::fs::write(&tmp, "newer").unwrap();
    replace_file(&tmp, &target).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "newer");
    assert!(!aside.exists());
    // A legacy fixed-name aside beside a live target may
    // be the user's own backup: never deleted.
    let legacy = dir.join("config.bak.tmp");
    std::fs::write(&legacy, "mine").unwrap();
    std::fs::write(&tmp, "newest").unwrap();
    replace_file(&tmp, &target).unwrap();
    assert_eq!(std::fs::read_to_string(&legacy).unwrap(), "mine");
    let _ = std::fs::remove_dir_all(&dir);
}
