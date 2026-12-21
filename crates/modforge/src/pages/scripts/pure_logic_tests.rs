//! Tests for `scripts` (split out of `scripts.rs` for readability).

use super::{byte_to_char, char_to_byte, lua_highlight};
use crate::app::{ACCENT, MUTED, SUCCESS, TEXT};

#[test]
fn char_byte_round_trip_multibyte() {
    // ő/ű are 2 bytes, 🐾 is 4: classic off-by-one territory.
    let text = "aőb🐾c";
    assert_eq!(char_to_byte(text, 0), 0);
    assert_eq!(char_to_byte(text, 1), 1);
    assert_eq!(char_to_byte(text, 2), 3);
    assert_eq!(char_to_byte(text, 3), 4);
    assert_eq!(char_to_byte(text, 4), 8);
    assert_eq!(char_to_byte(text, 5), text.len());
    assert_eq!(char_to_byte(text, 99), text.len()); // clamped
    assert_eq!(char_to_byte("", 3), 0);
    for i in 0..=5 {
        assert_eq!(byte_to_char(text, char_to_byte(text, i)), i);
    }
    assert_eq!(byte_to_char(text, 999), 5); // clamped
    assert_eq!(byte_to_char("", 0), 0);
    // CJK (3 bytes each) and a combining mark (2 bytes, its
    // own char): cursor math is per char, not per grapheme.
    let cjk = "中文e\u{301}한";
    assert_eq!(char_to_byte(cjk, 2), 6);
    assert_eq!(char_to_byte(cjk, 3), 7);
    assert_eq!(char_to_byte(cjk, 4), 9);
    assert_eq!(byte_to_char(cjk, 6), 2);
    // Mid-char byte index clamps back to the boundary.
    assert_eq!(byte_to_char(cjk, 7), 3);
    assert_eq!(byte_to_char(cjk, 8), 3);
    for i in 0..=cjk.chars().count() {
        assert_eq!(byte_to_char(cjk, char_to_byte(cjk, i)), i);
    }
}

fn sections(source: &str) -> Vec<(String, egui::Color32)> {
    lua_highlight(source)
        .sections
        .iter()
        .map(|s| {
            (
                source[s.byte_range.start.0..s.byte_range.end.0].to_owned(),
                s.format.color,
            )
        })
        .collect()
}

#[test]
fn lua_highlight_keywords_strings_comments() {
    let src = "local x = \"héllo\" -- megjegyzés ő\nreturn x";
    let secs = sections(src);
    // Sections tile the whole source exactly.
    assert_eq!(
        secs.iter().map(|(t, _)| t.as_str()).collect::<String>(),
        src
    );
    assert!(secs.contains(&("local".into(), ACCENT)), "{secs:?}");
    assert!(secs.contains(&("return".into(), ACCENT)), "{secs:?}");
    assert!(secs.contains(&("\"héllo\"".into(), SUCCESS)), "{secs:?}");
    assert!(
        secs.contains(&("-- megjegyzés ő".into(), MUTED)),
        "{secs:?}"
    );
    // Identifiers containing keywords are not keywords.
    let secs = sections("locally = 1");
    assert!(secs.iter().all(|(_, c)| *c == TEXT), "{secs:?}");
    // Escaped quote does not end the string; unterminated
    // string at EOF does not panic or overrun.
    let secs = sections("s = \"a\\\"b\" t = 'x");
    assert!(secs.contains(&("\"a\\\"b\"".into(), SUCCESS)), "{secs:?}");
    assert_eq!(
        secs.iter().map(|(t, _)| t.as_str()).collect::<String>(),
        "s = \"a\\\"b\" t = 'x"
    );
    assert!(sections("").is_empty());
}
