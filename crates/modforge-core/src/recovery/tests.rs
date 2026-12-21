//! Tests for `recovery` (split out of `recovery.rs` for readability).

use super::*;

// The slot is process-global; keep all slot use in one test so
// parallel tests cannot race it.
#[test]
fn dump_round_trip_and_listing() {
    let dir = crate::util::temp_dir("recovery");
    set_recovery_snapshot(None);
    assert_eq!(dump_recovery(&dir), None, "no snapshot, no file");
    set_recovery_snapshot(Some("   \n".into()));
    assert_eq!(dump_recovery(&dir), None, "blank snapshot, no file");

    set_recovery_snapshot(Some("== script ==\nprint('hi')\n".into()));
    let path = dump_recovery(&dir).expect("dump written");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("recovery dump"), "{text}");
    assert!(text.contains("print('hi')"), "{text}");
    assert_eq!(dump_recovery(&dir), None, "slot cleared after dump");
    assert_eq!(recovery_files(&dir), vec![path]);

    // Unrelated files are not listed.
    std::fs::write(dir.join("modforge.log"), "x").unwrap();
    std::fs::write(dir.join("recovery-notes.md"), "x").unwrap();
    std::fs::write(dir.join("recovery-notes.txt"), "mine").unwrap();
    assert_eq!(recovery_files(&dir).len(), 1);
    assert!(recovery_files(&dir.join("missing")).is_empty());

    // Pruning keeps only the newest five dumps.
    for i in 0..7 {
        std::fs::write(
            dir.join(format!("recovery-2000010{i}-000000-000.txt")),
            "old",
        )
        .unwrap();
    }
    set_recovery_snapshot(Some("newest".into()));
    dump_recovery(&dir).expect("dump written");
    let files = recovery_files(&dir);
    assert_eq!(files.len(), 5, "{files:?}");
    // The user's own recovery-notes.txt is never pruned.
    assert_eq!(
        std::fs::read_to_string(dir.join("recovery-notes.txt")).unwrap(),
        "mine"
    );
}
