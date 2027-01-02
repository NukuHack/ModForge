//! Tests for `lua` (split out of `lua.rs` for readability).

use super::*;

#[test]
fn unedited_read_write_is_byte_exact() {
    // BOM + CRLF + no trailing newline: the editor holds
    // the exact String and save writes its bytes, so an
    // unedited save reproduces the file byte-for-byte.
    let dir = crate::util::temp_dir("lua-byte-exact");
    std::fs::create_dir_all(&dir).unwrap();
    let original = "\u{feff}print('hi')\r\nprint('bye')";
    std::fs::write(dir.join("x.lua"), original).unwrap();
    let script = LuaScript {
        inner: "Scripts/x.lua".into(),
        loose: Some(dir.join("x.lua")),
        pak: None,
        held: None,
    };
    let text = script.read().unwrap();
    assert_eq!(text, original);
    crate::util::write_atomic(&dir.join("x.lua"), text.as_bytes()).unwrap();
    assert_eq!(
        std::fs::read(dir.join("x.lua")).unwrap(),
        original.as_bytes()
    );
    // Non-UTF8 loose script: read refuses instead of
    // lossy-mangling it into the editor.
    std::fs::write(dir.join("bad.lua"), [0xE9, b'\n']).unwrap();
    let bad = LuaScript {
        inner: "Scripts/bad.lua".into(),
        loose: Some(dir.join("bad.lua")),
        pak: None,
        held: None,
    };
    bad.read().unwrap_err();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pak_script_read_is_strict_utf8() {
    let dir = crate::util::temp_dir("lua-utf8");
    std::fs::create_dir_all(&dir).unwrap();
    let pak = dir.join("Scripts.pak");
    crate::pak::write_pak(
        &pak,
        &[
            ("Scripts/good.lua".into(), b"print('hi')\r\n".to_vec()),
            ("Scripts/bad.lua".into(), vec![0xE9, b'\n']),
        ],
    )
    .unwrap();
    let good = LuaScript {
        inner: "Scripts/good.lua".into(),
        loose: None,
        pak: Some(pak.clone()),
        held: None,
    };
    assert_eq!(good.read().unwrap(), "print('hi')\r\n");
    let bad = LuaScript {
        inner: "Scripts/bad.lua".into(),
        loose: None,
        pak: Some(pak),
        held: None,
    };
    let err = bad.read().unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn refs_and_syntax() {
    let src = "Script.LoadScript(\"Scripts/Mods/my_mod_a.lua\")\n\
               Script.LoadScript( 'Scripts\\Mods\\my_mod_b.lua' )\n\
               local x = \"LoadScript(not a ref)\"";
    // the string literal also matches textually; both real refs found
    let refs = load_script_refs(src);
    assert!(refs.contains(&"Scripts/Mods/my_mod_a.lua".to_owned()));
    assert!(refs.contains(&"Scripts/Mods/my_mod_b.lua".to_owned()));

    assert!(syntax_problems("function f() if x then return 1 end end").is_empty());
    assert!(syntax_problems("-- comment with end\nlocal s = 'end'").is_empty());
    assert!(!syntax_problems("function f()").is_empty());
    assert!(!syntax_problems("end").is_empty());
    assert!(!syntax_problems("local s = \"oops").is_empty());
    assert!(syntax_problems("repeat local x = 1 until x").is_empty());
    assert!(syntax_problems("while true do break end").is_empty());
    assert!(syntax_problems("for i = 1, 3 do print(i) end").is_empty());
    assert!(syntax_problems("do local x = 1 end").is_empty());
    assert!(syntax_problems("for i = 1, 3 do while x do break end end").is_empty());
    assert!(syntax_problems(entry_point_template("my_mod", "My Mod").as_str()).is_empty());
}

#[test]
fn syntax_vanilla_forms_are_not_false_positives() {
    // Backslash-CRLF line continuation (vanilla player.lua).
    assert!(syntax_problems("local s = \"a\\\r\nb\"\r\n").is_empty());
    assert!(syntax_problems("local s = \"a\\\nb\"").is_empty());
    assert!(syntax_problems("local s = \"a\\\rb\"").is_empty());
    // Long brackets with levels, strings and comments.
    assert!(syntax_problems("local s = [==[a ]] \"quoted\" ]==]").is_empty());
    assert!(syntax_problems("--[==[ \"quoted\" ]] still comment ]==]\nlocal x = 1").is_empty());
    assert!(syntax_problems("--[[ \"quoted\" ]]\nlocal x = 1").is_empty());
    // BOM + shebang.
    assert!(syntax_problems("\u{feff}#!/usr/bin/lua\nlocal x = 'y'").is_empty());
    // Real errors still reported, with position.
    let p = syntax_problem_details("local a = 1\nlocal s = \"oops\n");
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].message, "unterminated string");
    assert_eq!((p[0].line, p[0].column), (2, 11));
    let p = syntax_problem_details("function f()\n");
    assert_eq!((p[0].line, p[0].column), (1, 1));
    assert!(!syntax_problem_details("local s = [==[oops ]]").is_empty());
}

#[test]
fn normalize_line_endings_lf_and_no_bom() {
    assert_eq!(normalize_line_endings("\u{feff}a\r\nb\rc\n"), "a\nb\nc\n");
    assert_eq!(normalize_line_endings("a\nb"), "a\nb");
}

fn complete_at(src: &str) -> Option<Completions> {
    completions(src, src.len())
}

fn inserts(c: &Completions) -> Vec<&str> {
    c.items.iter().map(|i| i.insert.as_str()).collect()
}

#[test]
fn complete_table_and_keyword_and_local() {
    let c = complete_at("Sys").unwrap();
    assert_eq!(inserts(&c), ["System"]);
    assert_eq!(c.items[0].kind, CompletionKind::Table);
    assert_eq!(c.replace_start, 0);

    let c = complete_at("local my_thing = 1\nmy_").unwrap();
    assert_eq!(inserts(&c), ["my_thing"]);
    assert_eq!(c.items[0].kind, CompletionKind::Identifier);

    let c = complete_at("fun").unwrap();
    assert!(inserts(&c).contains(&"function"));

    let c = complete_at("pri").unwrap();
    assert_eq!(inserts(&c), ["print"]);
    assert!(c.items[0].takes_args);

    // too short, exact word, and number literal: no popup
    assert!(complete_at("S").is_none());
    assert!(complete_at("System").is_none());
    assert!(complete_at("local x = 12").is_none());
    assert!(complete_at("local x = ").is_none());
}

#[test]
fn complete_api_table_members() {
    let c = complete_at("System.Log").unwrap();
    // the exact typed word "Log" does not complete to itself;
    // LogToConsole comes from the script_bind docs
    assert_eq!(inserts(&c), ["LogAlways", "LogToConsole"]);
    assert_eq!(c.replace_start, "System.".len());
    // documented parameter name; manual summary survives the merge
    assert_eq!(c.items[0].detail, "System.LogAlways(sText)");
    assert!(c.items[0].summary.contains("game log"));
    assert!(c.items[0].takes_args);

    // a table vanilla never calls, from script_bind only
    let c = complete_at("QuestSystem.ActivateQ").unwrap();
    assert_eq!(inserts(&c), ["ActivateQuest"]);
    assert!(c.items[0].detail.starts_with("QuestSystem.ActivateQuest("));

    // 134 documented System functions: the empty prefix ranks
    // confirmed-by-usage first and caps at MAX_COMPLETIONS, so
    // LogAlways needs a typed prefix (above) to surface.
    let c = complete_at("System.").unwrap();
    assert_eq!(c.items.len(), 50);
    assert!(inserts(&c).contains(&"AddCCommand"));

    // case-insensitive prefix still matches
    let c = complete_at("System.loga").unwrap();
    assert_eq!(inserts(&c), ["LogAlways"]);

    assert!(complete_at("System.Nope").is_none());
}

#[test]
fn complete_unknown_receiver_methods_and_members() {
    let src = "my_mod = {}\nfunction my_mod.OnGameplayStarted() end\nmy_mod.On";
    let c = complete_at(src).unwrap();
    assert_eq!(inserts(&c)[0], "OnGameplayStarted");
    assert!(c.items[0].detail.contains("defined in this file"));

    // colon receiver: method names across all API tables
    let c = complete_at("entity:Log").unwrap();
    assert!(inserts(&c).contains(&"LogAlways"));

    let c = complete_at("thing:Reg").unwrap();
    assert!(inserts(&c).contains(&"RegisterEventSystemListener"));

    // object-type methods: vanilla colon form, documented parameters
    let c = complete_at("soul:AddBu").unwrap();
    assert_eq!(inserts(&c), ["AddBuff"]);
    assert_eq!(c.items[0].detail, "soul:AddBuff(buff_id[, perk_id])");
}

#[test]
fn no_completion_in_strings_or_comments() {
    assert!(complete_at("local s = \"Sys").is_none());
    assert!(complete_at("-- Sys").is_none());
    assert!(complete_at("--[[ Sys").is_none());
    assert!(complete_at("local s = [[Sys").is_none());
    // after the string/comment ends, completion works again
    assert!(complete_at("local s = \"x\" Sys").is_some());
    assert!(complete_at("-- note\nSys").is_some());
    assert!(complete_at("local s = [[x]] Sys").is_some());
}

#[test]
fn completion_cursor_mid_word_and_unicode() {
    let src = "System.LogAlways";
    let c = completions(src, "System.Log".len()).unwrap();
    assert_eq!(c.prefix, "Log");
    assert_eq!(inserts(&c), ["LogAlways", "LogToConsole"]);

    let src = "-- árvíztűrő\nSys";
    let c = complete_at(src).unwrap();
    assert_eq!(inserts(&c), ["System"]);
}

#[test]
fn apply_completion_places_cursor() {
    let mut src = "System.Log".to_owned();
    let c = completions(&src, src.len()).unwrap();
    let end = src.len();
    let cursor = apply_completion(&mut src, end, &c, &c.items[0].clone());
    assert_eq!(src, "System.LogAlways()");
    assert_eq!(cursor, src.len() - 1);

    // existing parens are reused
    let mut src = "System.Log(\"x\")".to_owned();
    let at = "System.Log".len();
    let c = completions(&src, at).unwrap();
    let cursor = apply_completion(&mut src, at, &c, &c.items[0].clone());
    assert_eq!(src, "System.LogAlways(\"x\")");
    assert_eq!(cursor, "System.LogAlways(".len());

    // tables insert bare, ready for the user to type the dot
    let mut src = "Sys".to_owned();
    let c = completions(&src, src.len()).unwrap();
    let end = src.len();
    let cursor = apply_completion(&mut src, end, &c, &c.items[0].clone());
    assert_eq!(src, "System");
    assert_eq!(cursor, src.len());
}

#[test]
fn collect_loose_and_pak_scripts() {
    let dir = crate::util::temp_dir("lua");
    let scripts_dir = dir.join("Data/Scripts/Mods");
    std::fs::create_dir_all(&scripts_dir).unwrap();
    std::fs::write(scripts_dir.join("my_mod.lua"), "-- entry").unwrap();
    crate::pak::write_pak(
        &dir.join("Data/my_mod.pak"),
        &[
            ("Scripts/Mods/my_mod.lua".into(), b"-- pak copy".to_vec()),
            ("Scripts/Mods/my_mod_extra.lua".into(), b"-- extra".to_vec()),
            ("Libs/Tables/perk.xml".into(), b"<x/>".to_vec()),
        ],
    )
    .unwrap();
    let scripts = collect_scripts(&dir);
    assert_eq!(scripts.len(), 2);
    let entry = scripts.iter().find(|s| s.is_entry_point("my_mod")).unwrap();
    assert!(entry.loose.is_some(), "loose wins over pak");
    assert_eq!(entry.read().unwrap(), "-- entry");
    let extra = scripts
        .iter()
        .find(|s| !s.is_entry_point("my_mod"))
        .unwrap();
    assert_eq!(extra.read().unwrap(), "-- extra");
    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn missing_refs_bulk_reads_pak_and_loose() {
    let dir = crate::util::temp_dir("lua-missing");
    let scripts_dir = dir.join("Data/Scripts/Mods");
    std::fs::create_dir_all(&scripts_dir).unwrap();
    // Loose entry shadows the pak copy: only the loose refs count.
    std::fs::write(
        scripts_dir.join("my_mod.lua"),
        "Script.LoadScript(\"Scripts/Mods/my_mod_extra.lua\")\
         Script.LoadScript(\"Scripts/Mods/gone.lua\")",
    )
    .unwrap();
    crate::pak::write_pak(
        &dir.join("Data/my_mod.pak"),
        &[
            (
                "Scripts/Mods/my_mod.lua".into(),
                b"Script.LoadScript(\"Scripts/Mods/pak_only_gone.lua\")".to_vec(),
            ),
            (
                "Scripts/Mods/my_mod_extra.lua".into(),
                b"Script.LoadScript('Scripts\\Mods\\also_gone.lua')\
                  Script.LoadScript(\"Scripts/Mods/gone.lua\")"
                    .to_vec(),
            ),
        ],
    )
    .unwrap();
    let scripts = collect_scripts(&dir);
    let known: std::collections::HashSet<String> =
        scripts.iter().map(|s| s.inner.to_lowercase()).collect();
    assert_eq!(
        missing_load_script_refs(&scripts, &known),
        ["Scripts/Mods/gone.lua", "Scripts/Mods/also_gone.lua"]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn defined_completions_prefix_filtered_during_collection() {
    // Exact typed word never completes to itself;
    // case-insensitive prefix still matches; duplicates
    // collapse.
    let src = "local AlphaOne = 1\nlocal alphaTwo = 2\nlocal AlphaOne = 3\nlocal Beta = 4\nalp";
    let c = complete_at(src).unwrap();
    assert_eq!(inserts(&c), ["AlphaOne", "alphaTwo"]);
    let src = "local AlphaOne = 1\nAlphaOne";
    if let Some(c) = complete_at(src) {
        assert!(!inserts(&c).contains(&"AlphaOne"));
    }
    // Members only from the typed receiver.
    let src = "function hero.Zebra() end\nfunction villain.Zebu() end\nhero.Zeb";
    let c = complete_at(src).unwrap();
    assert_eq!(inserts(&c), ["Zebra"]);
}
