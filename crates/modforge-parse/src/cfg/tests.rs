//! Tests for `cfg` (split out of `cfg.rs` for readability).

use super::*;

#[test]
fn system_cfg_is_readonly_by_name() {
    for (path, want) in [
        ("system.cfg", true),
        ("C:/Games/KCD2/System.CFG", true),
        ("user.cfg", false),
        ("autoexec.cfg", false),
        ("my_system.cfg", false),
        ("system.cfg.bak", false),
    ] {
        assert_eq!(is_system_cfg(Path::new(path)), want, "{path}");
    }
}

#[test]
fn syntax_problems_are_conservative() {
    // Valid: settings, binds, commands, comments, parked
    // block, apostrophe, command with = in arguments.
    let valid = "; note\nr_VSync=1 ; vsync\nbind f1 \"wh_cheat_money 100\"\n\
                 echo don't\nwh_set a=b\n/* parked\nr_Old=1\n*/\nkey = --flag\n";
    assert_eq!(syntax_problems(valid), Vec::<String>::new());
    for (text, needle) in [
        ("/* parked\nr_VSync=1\n", "unterminated"),
        ("= 5\n", "invalid setting key"),
        ("9lives=1\n", "invalid setting key"),
        ("my-key=1\n", "invalid setting key"),
        ("bind f1\n", "incomplete bind"),
        ("bind\n", "incomplete bind"),
        ("name = \"unterminated\n", "unmatched double quote"),
    ] {
        let problems = syntax_problems(text);
        assert!(
            problems.iter().any(|p| p.contains(needle)),
            "{text:?}: {problems:?}"
        );
    }
    assert!(ini_syntax_problems("[video]\nwidth = 1920\nmy key.x-1 = v\n").is_empty());
    assert_eq!(ini_syntax_problems("[video\nwidth=1\n").len(), 1);
    assert_eq!(ini_syntax_problems("= v\n").len(), 1);
}

#[test]
fn value_starting_with_dashes_survives_rerender() {
    // Fuzz-nightly 2026-12-17: `key=\r--x ; note` rendered
    // `key=--x ; note`, which re-parsed with the value eaten
    // as a comment. A leading -- after `=` is the value.
    let doc = CfgDocument::parse("key=\r--x ; note\n");
    let rendered = doc.to_string();
    assert_eq!(CfgDocument::parse(&rendered).to_string(), rendered);
    assert!(rendered.contains("--x"), "{rendered}");
    let doc = CfgDocument::parse("key=val;--note\n");
    let rendered = doc.to_string();
    assert_eq!(CfgDocument::parse(&rendered).to_string(), rendered);
    // Fuzz-nightly 2026-12-23 (seed 51308128619185248): a
    // `\r` before a leading quote hid the quote boundary,
    // so the `;` inside the quotes split differently on
    // each render. `\r` is whitespace in split_comment.
    let doc = CfgDocument::parse("a=\r'x ; c' d;e\n");
    let rendered = doc.to_string();
    assert_eq!(CfgDocument::parse(&rendered).to_string(), rendered);
    // Fuzz-nightly 2026-12-24 (seed 51567077614029903):
    // `x=a;--` rendered `x=a -- `, which re-parsed as an
    // empty dashes comment and vanished. A bare marker
    // after `;` is an empty comment, like `x=a;` itself.
    for text in ["x=a;--\n", "x=a;//\n", "x=a; --\n"] {
        let rendered = CfgDocument::parse(text).to_string();
        assert_eq!(
            CfgDocument::parse(&rendered).to_string(),
            rendered,
            "fixpoint {text:?}"
        );
    }
    // Fuzz-nightly 2026-12-29 (seed 52508846077326822): an
    // empty value with a `;--note` comment rendered
    // `a= -- note`, which re-parsed with `-- note` as the
    // value. The comment stays behind `;` when there is no
    // value for it to trail. (An empty bind command is not
    // a typed bind at all; it stays a raw line verbatim.)
    let rendered = CfgDocument::parse("a=;--note\n").to_string();
    assert_eq!(CfgDocument::parse(&rendered).to_string(), rendered);
    assert!(rendered.contains("-- note"), "{rendered}");
    // cargo-fuzz 2026-12-31: `--note` behind `#`/`//` (not
    // just `;`) rendered behind `;` verbatim, then
    // re-parsed as a dashes comment. Same normalization
    // for every non-dashes marker, bare `--` included.
    for text in [
        "x=a #--note\n",
        "x=a //--note\n",
        "x=a #--\n",
        "x=a //--\n",
        "x=a #--#3#c\n",
    ] {
        let rendered = CfgDocument::parse(text).to_string();
        assert_eq!(
            CfgDocument::parse(&rendered).to_string(),
            rendered,
            "fixpoint {text:?}"
        );
    }
}

#[test]
fn leading_marker_value_is_spacing_independent() {
    // `key = --flag` used to eat the value as a comment
    // while `key=--flag` kept it: position (first token
    // after `=`), not spacing, decides.
    for text in [
        "key = --flag\n",
        "key=--flag\n",
        "key =\t--flag ; note\n",
        "key = //server/path\n",
    ] {
        let cfg = parse_config(text);
        let value = cfg.get("key").map(String::as_str);
        assert!(
            value.is_some_and(|v| v.starts_with("--") || v.starts_with("//")),
            "{text:?} -> {value:?}"
        );
        let doc = CfgDocument::parse(text);
        let rendered = doc.to_string();
        assert_eq!(
            CfgDocument::parse(&rendered).to_string(),
            rendered,
            "fixpoint {text:?}"
        );
    }
    assert_eq!(
        parse_config("key = --flag ; note\n")
            .get("key")
            .map(String::as_str),
        Some("--flag")
    );
    // A marker after value content is still a comment, and
    // the document keeps it as the comment (not duplicated).
    let doc = CfgDocument::parse("key = --flag ; note\n");
    assert_eq!(doc.to_string(), "key=--flag ; note\n");
    let doc = CfgDocument::parse("key = val -- note\n");
    assert_eq!(doc.get("key"), Some("val"));
    assert_eq!(doc.to_string(), "key=val -- note\n");
    // Bind command is a value position too.
    let doc = CfgDocument::parse("bind f1 --flag ; note\n");
    assert_eq!(doc.to_string(), "bind f1 --flag ; note\n");
    let doc = CfgDocument::parse("bind f1 cmd -- note\n");
    assert_eq!(doc.to_string(), "bind f1 cmd -- note\n");
}

#[test]
fn apostrophe_does_not_swallow_comment() {
    // Only paired quotes protect markers: `don't` and an
    // unmatched quote are literal, `'a;b'` is quoted.
    let cfg = parse_config("key = don't ; note\nother = 'a;b' ; note\nthird = \"open ; note\n");
    assert_eq!(cfg.get("key").map(String::as_str), Some("don't"));
    assert_eq!(cfg.get("other").map(String::as_str), Some("'a;b'"));
    assert_eq!(cfg.get("third").map(String::as_str), Some("\"open"));
    let doc = CfgDocument::parse("key = don't ; note\n");
    assert_eq!(doc.to_string(), "key=don't ; note\n");
    let doc = CfgDocument::parse("key = 'a;b' ; note\n");
    assert_eq!(doc.to_string(), "key='a;b' ; note\n");
}

#[test]
fn bom_and_non_utf8_and_case_variant_merge() {
    let cfg = parse_config("\u{feff}foo = 1\nbar = 2\n");
    assert_eq!(cfg.get("foo").map(String::as_str), Some("1"));
    let doc = CfgDocument::parse("\u{feff}foo = 1\n");
    assert_eq!(doc.get("foo"), Some("1"));
    assert_eq!(doc.to_string(), "foo=1\n");

    let dir = crate::util::temp_dir("cfg-lossy");
    // Legacy-codepage byte in a comment: settings survive.
    std::fs::write(dir.join("mod.cfg"), b"; caf\xe9\nfoo = 1\n").unwrap();
    assert_eq!(
        load_config_file(&dir.join("mod.cfg"))
            .get("foo")
            .map(String::as_str),
        Some("1")
    );
    assert_eq!(
        CfgDocument::load(&dir.join("mod.cfg")).get("foo"),
        Some("1")
    );
    // autoexec/user case variants merge into one cvar.
    std::fs::write(dir.join("autoexec.cfg"), "Foo = 1\nbar = 1\n").unwrap();
    std::fs::write(dir.join("user.cfg"), "foo = 2\n").unwrap();
    let game = load_game_config(dir.to_str().unwrap());
    assert_eq!(game.len(), 2, "{game:?}");
    assert_eq!(game.get("foo").map(String::as_str), Some("2"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unedited_save_is_byte_exact_edited_save_patches_touched_lines() {
    let dir = crate::util::temp_dir("cfg-byte-exact");
    // BOM + CRLF + spacing + no trailing newline.
    let original = "\u{feff}foo = 1 ; note\r\nbind  f1   cmd\r\n; tail";
    std::fs::write(dir.join("a.cfg"), original).unwrap();
    let mut doc = CfgDocument::load(&dir.join("a.cfg"));
    assert!(doc.is_unedited());
    assert!(
        doc.lossy_warnings().is_empty(),
        "{:?}",
        doc.lossy_warnings()
    );
    doc.save(&dir.join("a.cfg")).unwrap();
    assert_eq!(
        std::fs::read(dir.join("a.cfg")).unwrap(),
        original.as_bytes()
    );
    // Edited: only the touched line is rewritten; BOM,
    // CRLF, spacing and the no-trailing-newline tail are
    // byte-preserved.
    doc.set("foo", "2", None);
    assert!(!doc.is_unedited());
    doc.save(&dir.join("a.cfg")).unwrap();
    assert_eq!(
        std::fs::read(dir.join("a.cfg")).unwrap(),
        "\u{feff}foo=2 ; note\r\nbind  f1   cmd\r\n; tail".as_bytes()
    );
    // Non-UTF8: unedited byte-exact; an edit elsewhere
    // byte-patches (legacy bytes untouched); an edit
    // touching the non-UTF8 line itself is refused and
    // the file untouched.
    std::fs::write(dir.join("b.cfg"), b"; caf\xe9\nfoo = 1\n").unwrap();
    let mut doc = CfgDocument::load(&dir.join("b.cfg"));
    assert!(
        doc.lossy_warnings().iter().any(|w| w.contains("not UTF-8")),
        "{:?}",
        doc.lossy_warnings()
    );
    doc.save(&dir.join("b.cfg")).unwrap();
    assert_eq!(
        std::fs::read(dir.join("b.cfg")).unwrap(),
        b"; caf\xe9\nfoo = 1\n"
    );
    doc.set("foo", "2", None);
    doc.save(&dir.join("b.cfg")).unwrap();
    assert_eq!(
        std::fs::read(dir.join("b.cfg")).unwrap(),
        b"; caf\xe9\nfoo=2\n"
    );
    let mut doc = CfgDocument::load(&dir.join("b.cfg"));
    doc.lines[0] = CfgLine::Raw("; cafe".to_owned());
    let err = doc.save(&dir.join("b.cfg")).unwrap_err().to_string();
    assert!(err.contains("non-UTF8") && err.contains("line 1"), "{err}");
    assert_eq!(
        std::fs::read(dir.join("b.cfg")).unwrap(),
        b"; caf\xe9\nfoo=2\n",
        "refused save must not touch the file"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parse_and_save() {
    let cfg = parse_config(
        "; comment\n# hash\n// slashes\nfoo = bar ; inline\nbad-line = 1\n123 = x\nfoo = baz // trailing\nurl = http://example.com\n",
    );
    assert_eq!(
        cfg.get("url").map(String::as_str),
        Some("http://example.com"),
        "glued // is not a comment"
    );
    assert_eq!(cfg.get("foo").map(String::as_str), Some("baz"));
    assert_eq!(cfg.len(), 2);
    let dir = crate::util::temp_dir("cfg");
    std::fs::write(dir.join("mod.cfg"), "; keep me\nfoo = old\n").unwrap();
    let mut cfg = Config::new();
    cfg.insert("foo".into(), "new".into());
    save_mod_config(&dir, "mymod", &cfg).unwrap();
    let text = std::fs::read_to_string(dir.join("mod.cfg")).unwrap();
    assert!(text.contains("; keep me\nfoo=new"), "{text}");
    // Patching an existing file does not inject the
    // generated header into the user's own file.
    assert_eq!(text.matches("Generated by ModForge").count(), 0);
    save_mod_config(&dir, "mymod", &Config::new()).unwrap();
    let cleared = std::fs::read_to_string(dir.join("mod.cfg")).unwrap();
    assert!(!cleared.contains("foo="), "empty save clears: {cleared}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_without_existing_cfg_and_empty_config_creates_nothing() {
    // A mod that never had a mod.cfg must not gain a
    // header-only one from a manifest save/export syncing
    // its (empty) config — nor its folder, if that does
    // not exist yet either.
    let dir = crate::util::temp_dir("cfg-none");
    save_mod_config(&dir, "mymod", &Config::new()).unwrap();
    assert!(
        !dir.join("mod.cfg").exists(),
        "header-only mod.cfg invented"
    );
    let missing = dir.join("new_mod");
    save_mod_config(&missing, "mymod", &Config::new()).unwrap();
    assert!(!missing.exists(), "folder invented for an empty config");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn new_cfg_carries_settings_without_generated_header() {
    // Real settings for a mod without a mod.cfg (merged /
    // new mod) still create the file — silently dropping
    // them would lose config — but with the settings alone,
    // not the ~200-byte generated header. The header is
    // written only when an existing file is cleared.
    let dir = crate::util::temp_dir("cfg-new");
    let mut cfg = Config::new();
    cfg.insert("foo".into(), "bar".into());
    save_mod_config(&dir, "mymod", &cfg).unwrap();
    let text = std::fs::read_to_string(dir.join("mod.cfg")).unwrap();
    assert_eq!(text, "foo=bar\n");
    // Clearing that existing file leaves the header marker.
    save_mod_config(&dir, "mymod", &Config::new()).unwrap();
    let cleared = std::fs::read_to_string(dir.join("mod.cfg")).unwrap();
    assert!(cleared.contains("Generated by ModForge"), "{cleared}");
    assert!(!cleared.contains("foo="), "{cleared}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_preserves_binds_raw_and_comments() {
    let dir = crate::util::temp_dir("cfg-preserve");
    let original = "; header comment\nbind f1 wh_cheat_money 1000 ; cheat\nfoo = old ; inline\n/* parked\nbar = 1\n*/\n;baz = 2\nconsole_command arg\nfoo = older\n";
    std::fs::write(dir.join("Mod.CFG"), original).unwrap();
    // Unedited save: byte-identical, existing casing kept.
    let loaded = load_mod_config(&dir);
    save_mod_config(&dir, "mymod", &loaded).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("Mod.CFG")).unwrap(),
        original
    );
    #[cfg(target_os = "linux")]
    assert!(!dir.join("mod.cfg").exists());
    // Edited save: setting patched in place, everything
    // the model does not represent survives.
    let mut cfg = loaded;
    cfg.insert("foo".into(), "new".into());
    cfg.insert("added".into(), "1".into());
    save_mod_config(&dir, "mymod", &cfg).unwrap();
    let text = std::fs::read_to_string(dir.join("Mod.CFG")).unwrap();
    for kept in [
        "; header comment",
        "bind f1 wh_cheat_money 1000",
        "/* parked",
        "bar = 1",
        ";baz = 2",
        "console_command arg",
        // Untouched duplicate keeps its exact spacing
        // (edited-line preservation, not canonicalized).
        "foo = old ; inline",
        "foo=new",
        "added=1",
    ] {
        assert!(text.contains(kept), "{kept} in {text}");
    }
    // Clearing settings keeps binds/comments.
    save_mod_config(&dir, "mymod", &Config::new()).unwrap();
    let text = std::fs::read_to_string(dir.join("Mod.CFG")).unwrap();
    assert!(!text.contains("foo=") && !text.contains("foo ="), "{text}");
    assert!(text.contains("bind f1"), "{text}");
    // Non-UTF8 is refused, not overwritten.
    std::fs::write(dir.join("Mod.CFG"), [0xE9, b'\n']).unwrap();
    save_mod_config(&dir, "mymod", &cfg).unwrap_err();
    assert_eq!(std::fs::read(dir.join("Mod.CFG")).unwrap(), [0xE9, b'\n']);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn invalid_comment_markers_parse_warn_and_rewrite_as_semicolon() {
    // Game log 2026-12-24: `//` lines are "invalid
    // configuration line" errors; `#` is the same class.
    // Both parse as comments, warn once per kind, and
    // render/save as `;`.
    let text = "// header\n# old style\n; fine\nr_VSync=1 // vsync\n\
                r_Foo=2 # foo\nbind f1 cmd // bind note\n//r_Old=3\n";
    let doc = CfgDocument::parse(text);
    assert_eq!(doc.get("r_VSync"), Some("1"));
    assert_eq!(doc.get("r_Foo"), Some("2"));
    assert_eq!(doc.get("r_Old"), None, "commented out, not active");
    let rendered = doc.to_string();
    assert_eq!(
        rendered,
        "; header\n; old style\n; fine\nr_VSync=1 ; vsync\n\
         r_Foo=2 ; foo\nbind f1 cmd ; bind note\n;r_Old=3\n"
    );
    // Render is a fixpoint.
    assert_eq!(CfgDocument::parse(&rendered).to_string(), rendered);
    // One warning per kind, not per line.
    let warnings = invalid_comment_warnings(text);
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains("'//'"), "{warnings:?}");
    assert!(warnings[1].contains("'#'"), "{warnings:?}");
    assert!(warnings.iter().all(|w| w.contains("undefined behaviour")));
    // The editor surface carries the same warnings.
    assert!(
        doc.lossy_warnings()
            .iter()
            .any(|w| w.contains("'//' comments are not valid")),
        "{:?}",
        doc.lossy_warnings()
    );
    // Valid-only comments warn about nothing.
    assert!(invalid_comment_warnings("; a\nkey=1 ; b\nkey2=2 -- c\n").is_empty());
}

#[test]
fn invalid_markers_convert_on_unedited_save_valid_stays_byte_exact() {
    let dir = crate::util::temp_dir("cfg-invalid-markers");
    // Unedited save: markers convert surgically, spacing /
    // CRLF / BOM otherwise byte-for-byte.
    let path = dir.join("user.cfg");
    std::fs::write(&path, "\u{feff}// header\r\nkey = 1 // note\r\n# tail\r\n").unwrap();
    CfgDocument::load(&path).save(&path).unwrap();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        "\u{feff}; header\r\nkey = 1 ; note\r\n; tail\r\n".as_bytes()
    );
    // Only valid `;` comments: byte-exact, untouched.
    let valid = "; header\r\nkey = 1 ; note\r\n";
    std::fs::write(&path, valid).unwrap();
    CfgDocument::load(&path).save(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), valid);
    // save_mod_config with matching settings still converts.
    let mod_dir = dir.join("mymod");
    std::fs::create_dir_all(&mod_dir).unwrap();
    std::fs::write(mod_dir.join("mod.cfg"), "// hi\nr_VSync=1 # on\n").unwrap();
    let config = load_mod_config(&mod_dir);
    save_mod_config(&mod_dir, "mymod", &config).unwrap();
    assert_eq!(
        std::fs::read_to_string(mod_dir.join("mod.cfg")).unwrap(),
        "; hi\nr_VSync=1 ; on\n"
    );
}

#[test]
fn marker_lookalikes_in_values_are_not_comments() {
    // Leading markers after `=` are values, quoted markers
    // are text, `;//` is a valid comment whose text starts
    // with slashes, block comments are left alone.
    for text in [
        "key = //server/path\n",
        "key = #fff\n",
        "key = 'a // b' ; note\n",
        "key=1 ; // slashes are the comment text\n",
        "/* parked\n// not a cfg comment\n*/\nkey=1\n",
    ] {
        assert!(invalid_comment_warnings(text).is_empty(), "{text:?}");
        assert_eq!(rewrite_invalid_comment_markers(text), text, "{text:?}");
        let rendered = CfgDocument::parse(text).to_string();
        assert_eq!(
            CfgDocument::parse(&rendered).to_string(),
            rendered,
            "fixpoint {text:?}"
        );
    }
    assert_eq!(
        parse_config("key = #fff\n").get("key").map(String::as_str),
        Some("#fff")
    );
    // Trailing `#` after value content is a comment, like `//`.
    assert_eq!(
        parse_config("key = val # note\n")
            .get("key")
            .map(String::as_str),
        Some("val")
    );
}

#[test]
fn edited_save_preserves_untouched_spacing_markers_and_endings() {
    let dir = crate::util::temp_dir("cfg-patch-lines");
    // Mixed spacing/markers/endings; edit one setting,
    // delete one, append one.
    let original = "; head  \r\nfoo   =   1 ; keep\nbar=2 -- dashes\r\n// invalid\nbaz = 3";
    std::fs::write(dir.join("a.cfg"), original).unwrap();
    let mut doc = CfgDocument::load(&dir.join("a.cfg"));
    doc.set("bar", "20", None);
    doc.remove("baz");
    doc.set("added", "1", None);
    doc.save(&dir.join("a.cfg")).unwrap();
    assert_eq!(
        std::fs::read(dir.join("a.cfg")).unwrap(),
        // foo line byte-identical, bar rewritten with its
        // CRLF, invalid marker converted surgically, baz
        // gone, appended line takes the dominant ending
        // and no trailing newline is invented.
        "; head  \r\nfoo   =   1 ; keep\nbar=20 -- dashes\r\n; invalid\nadded=1".as_bytes()
    );
    // Scattered duplicate resolution: untouched lines
    // between the duplicates keep their spacing.
    let original = "foo = 1\nkeep   =   x\nfoo = 2\n";
    std::fs::write(dir.join("b.cfg"), original).unwrap();
    let mut doc = CfgDocument::load(&dir.join("b.cfg"));
    doc.remove_earlier_duplicates();
    doc.save(&dir.join("b.cfg")).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("b.cfg")).unwrap(),
        "keep   =   x\nfoo = 2\n"
    );
    // save_mod_config patches only the synced lines.
    let mod_dir = dir.join("mymod");
    std::fs::create_dir_all(&mod_dir).unwrap();
    std::fs::write(
        mod_dir.join("mod.cfg"),
        "; keep  me\r\nfoo   =   old\r\nbind  f1  cmd\r\n",
    )
    .unwrap();
    let mut cfg = Config::new();
    cfg.insert("foo".into(), "new".into());
    cfg.insert("added".into(), "1".into());
    save_mod_config(&mod_dir, "mymod", &cfg).unwrap();
    assert_eq!(
        std::fs::read(mod_dir.join("mod.cfg")).unwrap(),
        "; keep  me\r\nfoo=new\r\nbind  f1  cmd\r\nadded=1\r\n".as_bytes()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
