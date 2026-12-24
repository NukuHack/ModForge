//! Tests for `cfg` (split out of `cfg.rs` for readability).

use super::*;
use std::collections::BTreeSet;

#[test]
fn parse_config_last_assignment_wins_at_its_position() {
    let map = parse_config("Foo=1\nbar=2\nFOO=3\nbaz=4\nBar=5\n");
    let pairs: Vec<(&str, &str)> = map.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(pairs, [("FOO", "3"), ("baz", "4"), ("Bar", "5")]);
}

#[test]
fn merge_configs_overlay_wins_at_overlay_position() {
    let base = parse_config("Foo=1\nbar=2\nbaz=3\n");
    let overlay = parse_config("foo=9\nqux=4\n");
    let merged = merge_configs(base, overlay);
    let pairs: Vec<(&str, &str)> = merged
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [("bar", "2"), ("baz", "3"), ("foo", "9"), ("qux", "4")]
    );
}

#[test]
fn document_round_trip_preserves_comments() {
    let text = "; my config\n\nfoo = bar ; inline note\n// about baz\nbaz = 1 // one\nweird line\n";
    let mut doc = CfgDocument::parse(text);
    // settings normalize to spec form cvar=value (no spaces);
    // invalid `//` markers normalize to the valid `;`
    assert_eq!(
        doc.to_string(),
        "; my config\n\nfoo=bar ; inline note\n; about baz\nbaz=1 ; one\nweird line\n"
    );
    doc.set("foo", "new", None);
    doc.set("wh_sys_PreferredDB", "XML", Some("editor table format"));
    assert_eq!(doc.get("foo"), Some("new"));
    let out = doc.to_string();
    assert!(out.contains("foo=new ; inline note"), "{out}");
    assert!(
        out.contains("; editor table format\nwh_sys_PreferredDB=XML"),
        "{out}"
    );
    doc.remove("baz");
    assert_eq!(doc.get("baz"), None);
}

#[test]
fn duplicates_block_comments_binds_and_case() {
    let text = "r_VSync = 0\nR_VSYNC = 1\nbind 6 t_scale 0.3\n/*\nr_VSync = 9\nold = 1\n*/\n;r_MotionBlur = 1\nempty =\nr_MotionBlur 1\n";
    let mut doc = CfgDocument::parse(text);
    assert_eq!(
        doc.get("r_vsync"),
        Some("1"),
        "last assignment wins, case-insensitive"
    );
    assert_eq!(
        doc.get("old"),
        None,
        "block-commented settings are inactive"
    );
    let summary = doc.summary();
    assert_eq!(summary.duplicate_keys, 1);
    assert_eq!(summary.duplicate_lines, 1);
    assert_eq!(summary.empty_values, 1);
    assert_eq!(summary.binds, 1);
    assert!(summary.commented_settings >= 2);
    let analysis = doc.analysis();
    assert_eq!(analysis[0].duplicate, DuplicateState::Shadowed);
    assert_eq!(analysis[1].duplicate, DuplicateState::Effective);
    assert_eq!(doc.remove_earlier_duplicates(), 1);
    assert_eq!(doc.get("r_VSync"), Some("1"));
    // enabling a block-commented line inserts an active copy after the block
    let old_index = doc
        .lines
        .iter()
        .position(|l| matches!(l, CfgLine::Raw(t) if t == "old = 1"))
        .unwrap();
    assert!(doc.enable_commented(old_index));
    assert_eq!(doc.get("old"), Some("1"));
    assert!(doc.to_string().contains("/*\nr_VSync = 9\nold = 1\n*/"));
    // parse_config agrees
    let cfg = parse_config(text);
    assert_eq!(cfg.get("R_VSYNC").map(String::as_str), Some("1"));
    assert!(!cfg.contains_key("old"));
    assert_eq!(cfg.get("r_MotionBlur").map(String::as_str), Some("1"));
}

#[test]
fn comment_out_and_enable_preserves_inline_comment() {
    for (text, round_trip) in [
        ("r_VSync=1 ; keep me\n", "r_VSync=1 ; keep me\n"),
        // `//` is invalid cfg syntax: it comes back as `;`.
        ("r_VSync=1 // keep me\n", "r_VSync=1 ; keep me\n"),
        ("r_VSync=1 -- keep me\n", "r_VSync=1 -- keep me\n"),
        (
            "bind 6 t_scale 0.3 ; slow-mo\n",
            "bind 6 t_scale 0.3 ; slow-mo\n",
        ),
        (
            "bind 6 t_scale 0.3 // slow-mo\n",
            "bind 6 t_scale 0.3 ; slow-mo\n",
        ),
    ] {
        let mut doc = CfgDocument::parse(text);
        assert!(doc.comment_out(0), "{text}");
        assert!(doc.enable_commented(0), "{text}");
        assert_eq!(doc.to_string(), round_trip, "round-trip {text:?}");
    }
    // Already-commented lines in a file keep their inline comment
    // when enabled, whatever the outer marker was.
    for (commented, enabled) in [
        (";r_VSync=1 ; keep me\n", "r_VSync=1 ; keep me\n"),
        (";r_VSync=1 // keep me\n", "r_VSync=1 ; keep me\n"),
        ("//r_VSync=1 ; keep me\n", "r_VSync=1 ; keep me\n"),
        ("// r_VSync=1 // keep me\n", "r_VSync=1 ; keep me\n"),
    ] {
        let mut doc = CfgDocument::parse(commented);
        assert!(doc.enable_commented(0), "{commented}");
        assert_eq!(doc.to_string(), enabled);
    }
}

#[test]
fn duplicate_groups_and_git_style_resolution() {
    let text = "; header\n\
                r_VSync = 0 ; old note\n\
                sys_MaxFPS = 60\n\
                R_VSYNC = 1 ; new note\n\
                e_Shadows = 2\n\
                e_Shadows = 2\n";
    let doc = CfgDocument::parse(text);
    let groups = doc.duplicate_groups();
    assert_eq!(groups.len(), 2);
    let vsync = &groups[0];
    assert_eq!(vsync.key, "R_VSYNC");
    assert!(!vsync.same_value);
    assert_eq!(vsync.occurrences.len(), 2);
    assert!(!vsync.occurrences[0].effective);
    assert!(vsync.occurrences[1].effective);
    assert!(groups[1].same_value, "same value is obvious");

    // Keep the earlier line in place, delete the effective one.
    let mut doc = CfgDocument::parse(text);
    assert_eq!(
        doc.resolve_duplicate(
            "r_vsync",
            1,
            CfgDuplicateResolution::default(),
            CfgDuplicatePlacement::KeepChosenLine,
            CfgDuplicateOthers::Delete,
        ),
        Some(1)
    );
    assert_eq!(doc.get("r_VSync"), Some("0"));
    assert!(doc.to_string().contains("r_VSync=0 ; old note"));
    assert!(!doc.to_string().contains("R_VSYNC=1"));

    // Move the earlier value/comment to the last line, comment
    // out the earlier occurrence instead of deleting it.
    let mut doc = CfgDocument::parse(text);
    assert_eq!(
        doc.resolve_duplicate(
            "r_VSync",
            1,
            CfgDuplicateResolution {
                value_override: Some("2"),
                ..CfgDuplicateResolution::default()
            },
            CfgDuplicatePlacement::KeepLastLine,
            CfgDuplicateOthers::CommentOut,
        ),
        Some(1)
    );
    let out = doc.to_string();
    assert!(out.contains(";r_VSync=0 ; old note"), "{out}");
    assert!(out.contains("R_VSYNC=2 ; old note"), "{out}");
    assert_eq!(doc.get("r_VSync"), Some("2"));

    // Hand-merge pieces from the red line: keep the effective
    // line/value, but take the deleted line's key spelling and
    // comment, with a manually edited comment on top.
    let mut doc = CfgDocument::parse(text);
    assert_eq!(
        doc.resolve_duplicate(
            "r_VSync",
            3,
            CfgDuplicateResolution {
                key_override: Some(" r_VSync "),
                value_override: Some("1"),
                comment_override: Some(Some("old note / new note")),
            },
            CfgDuplicatePlacement::KeepChosenLine,
            CfgDuplicateOthers::Delete,
        ),
        Some(1)
    );
    assert!(doc.to_string().contains("r_VSync=1 ; old note / new note"));
    // Comment can be cleared, and a different cvar name is rejected.
    let mut doc = CfgDocument::parse(text);
    assert_eq!(
        doc.resolve_duplicate(
            "r_VSync",
            3,
            CfgDuplicateResolution {
                comment_override: Some(None),
                ..CfgDuplicateResolution::default()
            },
            CfgDuplicatePlacement::KeepChosenLine,
            CfgDuplicateOthers::Delete,
        ),
        Some(1)
    );
    assert!(doc.to_string().contains("R_VSYNC=1\n"));
    let mut doc = CfgDocument::parse(text);
    assert_eq!(
        doc.resolve_duplicate(
            "r_VSync",
            3,
            CfgDuplicateResolution {
                key_override: Some("sys_MaxFPS"),
                ..CfgDuplicateResolution::default()
            },
            CfgDuplicatePlacement::KeepChosenLine,
            CfgDuplicateOthers::Delete,
        ),
        None
    );

    // Stale choices are rejected, not guessed.
    let mut doc = CfgDocument::parse(text);
    assert_eq!(
        doc.resolve_duplicate(
            "r_VSync",
            2,
            CfgDuplicateResolution::default(),
            CfgDuplicatePlacement::KeepChosenLine,
            CfgDuplicateOthers::Delete,
        ),
        None
    );
    assert_eq!(doc.to_string(), CfgDocument::parse(text).to_string());
}

#[test]
fn catalog_covers_cleanup_keys_and_semantics() {
    let catalog = cvar_catalog();
    assert!(catalog.len() >= 487, "catalog rows: {}", catalog.len());
    let mut seen = BTreeSet::new();
    for info in catalog {
        assert!(
            seen.insert(info.key.to_ascii_lowercase()),
            "duplicate {}",
            info.key
        );
        assert!(!info.description.is_empty(), "{}", info.key);
        assert!(!info.category.is_empty(), "{}", info.key);
        // Descriptions say what the setting configures, not what
        // cleanup.cfg chose to do with it.
        let description = info.description.to_ascii_lowercase();
        assert!(
            [
                "controls ",
                "sets ",
                "selects ",
                "caps ",
                "names ",
                "records "
            ]
            .iter()
            .any(|prefix| description.starts_with(prefix)),
            "{} description does not state what it configures: {}",
            info.key,
            info.description
        );
        for banned in ["cleanup", "toggle for", "default is", " you ", " your "] {
            assert!(
                !description.contains(banned),
                "{} description contains {banned:?}: {}",
                info.key,
                info.description
            );
        }
        if let Some((min, max)) = info.suggested_range {
            assert!(min <= max, "{}", info.key);
            // Suggested/documented/default values must not
            // contradict the suggested range shown next to them.
            let values = info
                .documented_values
                .iter()
                .chain(info.suggested_values.iter())
                .map(|choice| choice.value.as_str())
                .chain(info.default_value.as_deref());
            for value in values {
                if let Ok(number) = value.trim().parse::<f64>() {
                    assert!(
                        (min..=max).contains(&number),
                        "{} value {value} outside suggested range {min}..{max}",
                        info.key
                    );
                }
            }
        }
    }
    for key in [
        "wh_sys_PreferredDB",
        "sys_pakPriority",
        "r_TexturesStreaming",
        "wh_e_hlodvegetationswitchingdistances",
        "e_svoTI_AsyncCompute",
        "wh_cs_playerinputmouseunlockminoppangle",
        "t_scale",
    ] {
        assert!(cvar_info(key).is_some(), "missing {key}");
        assert!(cvar_info(&key.to_ascii_uppercase()).is_some(), "case {key}");
    }
    let vsync = cvar_info("r_VSync").unwrap();
    assert_eq!(vsync.documented_values.len(), 3);
    assert!(vsync.warnings_for("7")[0].contains("Undocumented value"));
    let fps = cvar_info("sys_MaxFPS").unwrap();
    assert!(fps.suggested_range.is_some());
    assert!(fps.warnings_for("999")[0].contains("guidance only"));
    assert!(fps.warnings_for("")[0].contains("Empty value"));
}

#[test]
fn cvar_dump_parsing() {
    let dump = parse_cvar_dump(
        "r_VSync = 1 [REQUIRE_APP_RESTART]\nwh_cheat_money (Command)\nsys_MaxFPS = -1 []\nnot a cvar line with spaces\n",
    );
    assert_eq!(dump.len(), 3);
    let vsync = dump.iter().find(|d| d.name == "r_VSync").unwrap();
    assert_eq!(vsync.flags, ["REQUIRE_APP_RESTART"]);
    assert!(dump
        .iter()
        .any(|d| d.name == "wh_cheat_money" && d.is_command()));
}

#[test]
fn replace_text_keeps_original_snapshot() {
    let mut doc = CfgDocument::parse("r_Width=1920\r\n; note\r\n");
    assert!(doc.is_unedited());
    doc.replace_text("r_Width = 1280\n; note\n");
    assert!(!doc.is_unedited());
    assert_eq!(doc.get("r_width"), Some("1280"));
    // Typing back to the original lines restores the
    // byte-exact unedited state.
    doc.replace_text("r_Width=1920\n; note\n");
    assert!(doc.is_unedited());
}
