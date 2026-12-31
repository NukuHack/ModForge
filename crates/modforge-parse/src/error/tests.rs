//! Tests for `error` (split out of `error.rs` for readability).

use super::*;

#[test]
fn msg_literal_is_borrowed() {
    assert!(matches!(
        Error::msg("literal"),
        Error::Msg(std::borrow::Cow::Borrowed("literal"))
    ));
    assert!(matches!(
        Error::msg(format!("owned {}", 1)),
        Error::Msg(std::borrow::Cow::Owned(_))
    ));
    assert_eq!(Error::from("x").to_string(), "x");
}

#[test]
fn typed_kinds_display_english_fallback() {
    let e = Error::DiskSpace {
        what: "export".to_owned(),
        needed: 2048,
        free: 512,
        path: "/game/Mods".into(),
    };
    assert!(matches!(e, Error::DiskSpace { .. }));
    let text = e.to_string();
    assert!(text.contains("Not enough disk space for export"), "{text}");
    assert!(!text.contains("  "), "{text}");
    assert_eq!(
        Error::UnsafePath {
            name: "../evil".to_owned()
        }
        .to_string(),
        "Blocked unsafe entry: ../evil"
    );
    assert_eq!(
        Error::Parse {
            file: "item.xsd".to_owned(),
            detail: "malformed".to_owned()
        }
        .to_string(),
        "item.xsd: malformed"
    );
}

#[test]
fn cancelled_kind_keeps_exact_text() {
    let e = Error::Cancelled {
        detail: "export cancelled during paks (1/9 phases done)".to_owned(),
    };
    assert!(e.is_cancelled());
    assert_eq!(
        e.to_string(),
        "export cancelled during paks (1/9 phases done)"
    );
    assert!(!Error::msg("export cancelled").is_cancelled());
}
