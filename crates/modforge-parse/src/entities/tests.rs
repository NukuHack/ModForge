//! Tests for `entities` (split out of `entities.rs` for readability).

use super::*;

#[test]
fn parse_and_render_roundtrip() {
    let text = "<Entity\r\n\tName=\"AISpawner\"\r\n\tScript=\"Scripts/Entities/AI/AISpawner.lua\"\r\n\tInvisible=\"1\"\r\n\tNoEntityTableInGame=\"1\"\r\n/>";
    let def = EntityDef::parse(text, "Entities/AISpawner.ent".into(), None, None).unwrap();
    assert_eq!(def.name, "AISpawner");
    assert_eq!(
        def.script.as_deref(),
        Some("Scripts/Entities/AI/AISpawner.lua")
    );
    assert!(def.invisible);
    assert_eq!(
        def.extra_attrs,
        [("NoEntityTableInGame".to_owned(), "1".to_owned())]
    );
    let again = EntityDef::parse(&def.render(), def.inner.clone(), None, None).unwrap();
    assert_eq!(again, def);

    // no Script attribute is valid vanilla (areas/volumes)
    let def = EntityDef::parse(
        "<Entity Name=\"AreaBox\" Invisible=\"1\" />",
        "Entities/AreaBox.ent".into(),
        None,
        None,
    )
    .unwrap();
    assert_eq!(def.script, None);

    assert!(EntityDef::parse("<NotEntity Name=\"x\"/>", "x.ent".into(), None, None).is_none());
    assert!(EntityDef::parse("<Entity Script=\"a.lua\"/>", "x.ent".into(), None, None).is_none());
    assert!(EntityDef::parse("not xml", "x.ent".into(), None, None).is_none());
}

#[test]
fn unedited_render_is_byte_exact_edited_render_patches_in_place() {
    // CRLF, no trailing newline, comment, child element,
    // Invisible="true": all survive unedited AND edited
    // renders — only the changed attribute is patched.
    let text = "<!-- helper -->\r\n<Entity Name=\"Area\" Invisible=\"true\">\r\n\t<Child X=\"1\"/>\r\n</Entity>";
    let mut def = EntityDef::parse(text, "Entities/Area.ent".into(), None, None).unwrap();
    assert!(def.is_unedited());
    assert!(def.preserves_trivia());
    assert!(
        def.lossy_warnings().is_empty(),
        "{:?}",
        def.lossy_warnings()
    );
    assert_eq!(def.render(), text);
    def.invisible = false;
    assert!(!def.is_unedited());
    assert_eq!(
        def.render(),
        "<!-- helper -->\r\n<Entity Name=\"Area\">\r\n\t<Child X=\"1\"/>\r\n</Entity>"
    );
    // Renaming touches only the Name value spelling.
    def.invisible = true;
    def.name = "Area2".to_owned();
    assert_eq!(
        def.render(),
        text.replace("Name=\"Area\"", "Name=\"Area2\"")
    );
    // Adding a script appends the attribute; children and
    // the Invisible="true" spelling survive.
    def.name = "Area".to_owned();
    def.script = Some("Scripts/Entities/Area.lua".to_owned());
    let rendered = def.render();
    assert!(
        rendered.contains("Script=\"Scripts/Entities/Area.lua\""),
        "{rendered}"
    );
    assert!(rendered.contains("Invisible=\"true\""), "{rendered}");
    assert!(rendered.contains("<Child"), "{rendered}");
    // Reverting every edit restores byte-exactness.
    def.script = None;
    assert_eq!(def.render(), text);
}

#[test]
fn edited_render_falls_back_canonical_with_warnings() {
    // Invalid `--` inside a comment: the forgiving loader
    // parses it, the trivia tree refuses — edited render
    // is canonical and lossy names the drops.
    let text = "<!-- a -- b -->\n<Entity Name=\"Area\" Invisible=\"1\">\n<Child/>\n</Entity>\n";
    let mut def = EntityDef::parse(text, "Entities/Area.ent".into(), None, None).unwrap();
    assert!(!def.preserves_trivia());
    assert_eq!(def.render(), text, "unedited stays byte-exact");
    let lossy = def.lossy_warnings().join("; ");
    assert!(lossy.contains("comment"), "{lossy}");
    assert!(lossy.contains("child elements"), "{lossy}");
    def.invisible = false;
    let rendered = def.render();
    assert!(rendered.starts_with("<Entity\n"), "{rendered}");
    assert!(!rendered.contains("Child"), "{rendered}");
}

#[test]
fn made_up_names_and_paths_are_accepted() {
    assert!(entity_name_valid("MyBrandNewThing"));
    assert!(entity_name_valid("my thing-2"));
    assert!(!entity_name_valid(""));
    assert!(!entity_name_valid("a/b"));
    assert!(!entity_name_valid(".."));

    assert_eq!(
        normalize_script_path("Scripts\\Entities\\MyThing.lua").as_deref(),
        Some("Scripts/Entities/MyThing.lua")
    );
    assert_eq!(
        normalize_script_path("Data/Scripts/Entities/MyThing").as_deref(),
        Some("Scripts/Entities/MyThing.lua")
    );
    assert_eq!(
        normalize_script_path("./totally/made/up.lua").as_deref(),
        Some("totally/made/up.lua")
    );
    assert_eq!(normalize_script_path(""), None);
    // Multi-byte chars straddling the Data/ check.
    assert_eq!(
        normalize_script_path("ééé/Scripts/X.lua").as_deref(),
        Some("ééé/Scripts/X.lua")
    );
    assert_eq!(normalize_script_path("../outside.lua"), None);
    assert_eq!(normalize_script_path("Scripts/../../outside.lua"), None);
    assert_eq!(
        default_script_path("MyThing"),
        "Scripts/Entities/MyThing.lua"
    );
}

#[test]
fn collect_loose_and_pak_entities() {
    let dir = crate::util::temp_dir("ent");
    let ent_dir = dir.join("Data/Entities");
    std::fs::create_dir_all(&ent_dir).unwrap();
    std::fs::write(
        ent_dir.join("MyThing.ent"),
        "<Entity Name=\"MyThing\" Script=\"Scripts/Entities/MyThing.lua\" />",
    )
    .unwrap();
    std::fs::write(ent_dir.join("Broken.ent"), "not xml").unwrap();
    // Raw zip write: write_pak refuses the case-variant
    // duplicate entry a foreign tool could ship.
    {
        use std::io::Write as _;
        let file = std::fs::File::create(dir.join("Data/my_mod.pak")).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        for (name, body) in [
            ("Entities/MyThing.ent", "<Entity Name=\"PakCopy\" />"),
            (
                "Entities/Other.ent",
                "<Entity Name=\"Other\" Script=\"Scripts/Entities/Other.lua\" />",
            ),
            ("Scripts/Entities/Other.lua", "-- lua"),
            // Case-variant duplicate of Other: deduped,
            // not collected a second time.
            ("entities/other.ent", "<Entity Name=\"OtherCopy\" />"),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap()
    };
    let entities = collect_entities(&dir);
    assert_eq!(entities.len(), 2);
    let mine = entities.iter().find(|e| e.name == "MyThing").unwrap();
    assert!(mine.loose.is_some(), "loose wins over pak");
    let other = entities.iter().find(|e| e.name == "Other").unwrap();
    assert!(other.pak.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn template_is_valid_lua_shape() {
    let tpl = entity_script_template("MyThing");
    assert!(tpl.contains("MyThing ="));
    assert!(tpl.contains("function MyThing:OnInit()"));
    assert!(crate::lua::syntax_problems(&tpl).is_empty());
    // weird names still produce parseable Lua
    let tpl = entity_script_template("2 weird-name");
    assert!(crate::lua::syntax_problems(&tpl).is_empty(), "{tpl}");
}
