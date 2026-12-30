//! Tests for `mods` (mod_order.txt parsing).

use super::*;

#[test]
fn parse_mod_order_comments_whitelist_and_duplicates() {
    let parsed = parse_mod_order(
        "\u{feff}# load order\n\
         mod_b\n\
         \n\
         Folder Name # inline comment\n\
         mod_a#tight comment\n\
         MOD_B\n\
         ;; disabled_mod\n\
         mod_c ;; trailing\n",
    );
    assert_eq!(parsed.entries, ["mod_b", "Folder Name", "mod_a", "mod_c"]);
    assert!(
        parsed
            .warnings
            .iter()
            .any(|w| w.contains("duplicate") && w.contains("MOD_B")),
        "{:?}",
        parsed.warnings
    );
    assert!(
        parsed
            .warnings
            .iter()
            .any(|w| w.contains(";; comments") && w.contains("not verified")),
        "{:?}",
        parsed.warnings
    );
    // No ;; anywhere: no unverified-syntax warning.
    let plain = parse_mod_order("# only\nmod_a\n\nmod_b # note\n");
    assert_eq!(plain.entries, ["mod_a", "mod_b"]);
    assert!(plain.warnings.is_empty(), "{:?}", plain.warnings);
    // Empty / comment-only files parse empty, not error.
    assert_eq!(parse_mod_order(""), ModOrder::default());
    assert!(parse_mod_order("# nothing\n;; also nothing\n")
        .entries
        .is_empty());
    // CRLF and a lone semicolon line (not a comment
    // marker ModForge accepts) stay literal entries.
    let crlf = parse_mod_order("mod_a\r\n;mod_b\r\n");
    assert_eq!(crlf.entries, ["mod_a", ";mod_b"]);
}
