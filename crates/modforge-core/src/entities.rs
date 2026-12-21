//! Entity definitions (`.ent`): tiny XML files, one per entity class,
//! living at `Entities/<Name>.ent` in a pak (loose mirror:
//! `Data/Entities/<Name>.ent`, which export packs into `data.pak`).
//! The `Script` attribute points at the class's Lua file, e.g.
//! `Scripts/Entities/Triggers/AreaTrigger.lua`. Script is optional in
//! vanilla (area/volume classes have none), and a mod may reference a
//! script that does not exist yet — that is a warning, never a reason
//! to reject the `.ent`, so authors can create the definition first and
//! the Lua second (or the other way round).

use std::path::{Path, PathBuf};

/// One `.ent` file belonging to a mod, loose or inside a pak.
/// Equality ignores the original snapshot (provenance for
/// byte-exact render, not content).
#[derive(Debug, Clone)]
pub struct EntityDef {
    /// Path inside the mod's Data mirror, e.g. `Entities/MyThing.ent`.
    pub inner: String,
    /// Loose file on disk when present (editable in place).
    pub loose: Option<PathBuf>,
    /// Pak it was found in, when not loose.
    pub pak: Option<PathBuf>,
    /// Entity class name (`Name` attribute).
    pub name: String,
    /// Lua script path (`Script` attribute), normalised to forward
    /// slashes. May point at a file that does not exist yet.
    pub script: Option<String>,
    /// `Invisible="1"` — editor-only helper entities (areas, volumes).
    pub invisible: bool,
    /// Any other attributes, preserved verbatim on save
    /// (e.g. `NoEntityTableInGame`, `BBoxSelection`).
    pub extra_attrs: Vec<(String, String)>,
    /// Original text + parsed-field snapshot, when parsed
    /// from a file: an unedited [`Self::render`] returns the
    /// original byte-for-byte (CRLF, comments, children and
    /// all); an edited render is canonical and `lossy`
    /// names what it drops. `None` for a newly created ent.
    pub original: Option<Box<OriginalEnt>>,
}

/// Snapshot of a parsed `.ent` (see [`EntityDef::original`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginalEnt {
    pub text: String,
    pub name: String,
    pub script: Option<String>,
    pub invisible: bool,
    pub extra_attrs: Vec<(String, String)>,
    /// What an edited save drops/moves (comments, child
    /// elements, CRLF, …), as warning strings.
    pub lossy: Vec<String>,
}

impl PartialEq for EntityDef {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
            && self.loose == other.loose
            && self.pak == other.pak
            && self.name == other.name
            && self.script == other.script
            && self.invisible == other.invisible
            && self.extra_attrs == other.extra_attrs
    }
}
impl Eq for EntityDef {}

impl EntityDef {
    /// Parse `.ent` contents. `None` when it is not an `<Entity>` with a
    /// `Name`. Unknown attributes are kept in `extra_attrs`.
    #[must_use]
    pub fn parse(
        text: &str,
        inner: String,
        loose: Option<PathBuf>,
        pak: Option<PathBuf>,
    ) -> Option<Self> {
        let node = crate::xml::parse_str(text)?;
        if !node.tag.eq_ignore_ascii_case("Entity") {
            return None;
        }
        let mut name = None;
        let mut script = None;
        let mut invisible = false;
        let mut extra_attrs = Vec::new();
        for (attr, value) in node.attrs {
            match attr.as_str() {
                "Name" => name = Some(value),
                "Script" => script = normalize_script_path(&value),
                "Invisible" => invisible = value == "1" || value.eq_ignore_ascii_case("true"),
                _ => extra_attrs.push((attr, value)),
            }
        }
        let name = name?;
        let mut lossy = crate::xml::lossy_warnings(text.as_bytes());
        if !node.children.is_empty() || !node.text.trim().is_empty() {
            lossy.push("child elements/text inside <Entity> dropped".to_owned());
        }
        Some(EntityDef {
            inner,
            loose,
            pak,
            original: Some(Box::new(OriginalEnt {
                text: text.to_owned(),
                name: name.clone(),
                script: script.clone(),
                invisible,
                extra_attrs: extra_attrs.clone(),
                lossy,
            })),
            name,
            script,
            invisible,
            extra_attrs,
        })
    }

    /// True when the fields still match the parsed snapshot:
    /// [`Self::render`] is then the original byte-for-byte.
    #[must_use]
    pub fn is_unedited(&self) -> bool {
        self.original.as_ref().is_some_and(|o| {
            o.name == self.name
                && o.script == self.script
                && o.invisible == self.invisible
                && o.extra_attrs == self.extra_attrs
        })
    }

    /// What an edited save drops/moves vs the original;
    /// empty for a new ent or a canonically-shaped original.
    #[must_use]
    pub fn lossy_warnings(&self) -> &[String] {
        self.original.as_ref().map_or(&[], |o| o.lossy.as_slice())
    }

    /// Render: the original byte-for-byte when unedited,
    /// else the vanilla layout (one attribute per line).
    #[must_use]
    pub fn render(&self) -> String {
        if self.is_unedited()
            && let Some(original) = &self.original
        {
            return original.text.clone();
        }
        use std::fmt::Write as _;
        let mut out = String::from("<Entity\n");
        let attrs = [
            ("Name", Some(self.name.as_str())),
            ("Script", self.script.as_deref()),
        ]
        .into_iter()
        .chain(self.invisible.then_some(("Invisible", Some("1"))))
        .chain(
            self.extra_attrs
                .iter()
                .map(|(a, v)| (a.as_str(), Some(v.as_str()))),
        );
        for (attr, value) in attrs.into_iter().filter_map(|(a, v)| v.map(|v| (a, v))) {
            let _ = writeln!(out, "\t{attr}=\"{}\"", crate::util::escape_xml(value));
        }
        out.push_str("/>\n");
        out
    }
}

/// Normalise a user-typed or picked script path to the inner form stored
/// in `Script="..."`: forward slashes, no leading `Data/` or `./`, and
/// a `.lua` extension appended when missing. Made-up paths are fine;
/// only empty paths and `..` escapes (which would write outside the
/// mod) return `None`.
#[must_use]
pub fn normalize_script_path(input: &str) -> Option<String> {
    let mut path = input.trim().replace('\\', "/");
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.to_owned();
    }
    if let Some(rest) = path.strip_prefix('/') {
        path = rest.to_owned();
    }
    // get(..5), not [..5]: a multi-byte char straddling
    // byte 5 made the slice panic on user-typed paths.
    if path.len() > 5
        && path
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("Data/"))
    {
        path = path[5..].to_owned();
    }
    if path.is_empty() || path.split('/').any(|part| part == ".." || part.is_empty()) {
        return None;
    }
    if !crate::util::ends_with_ignore_case(&path, ".lua") {
        path.push_str(".lua");
    }
    Some(path)
}

/// Default script path for a new entity class.
#[must_use]
pub fn default_script_path(entity_name: &str) -> String {
    format!("Scripts/Entities/{entity_name}.lua")
}

/// An entity name is usable as a class/file name when it is non-empty
/// and contains no path separators or other filename-hostile characters.
/// It does not need to exist anywhere — made-up names are the point.
#[must_use]
pub fn entity_name_valid(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.chars().any(|c| {
            matches!(
                c,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
            )
        })
}

/// All `.ent` definitions of a mod folder: loose under `Data/` plus
/// entries inside `Data/*.pak` (loose wins on duplicate inner paths).
/// Unparseable files are skipped, not fatal.
#[must_use]
pub fn collect_entities(mod_folder: &Path) -> Vec<EntityDef> {
    let mut entities = crate::pak::collect_mod_files(
        mod_folder,
        "ent",
        |inner, file| {
            let text = std::fs::read_to_string(file).ok()?;
            EntityDef::parse(&text, inner, Some(file.to_path_buf()), None)
        },
        |pak, wanted| {
            // `wanted` holds this pak's exact entry names
            // (already deduped case-insensitively against
            // loose files and earlier paks), so membership
            // is an exact set lookup. The old linear
            // eq_ignore_ascii_case scan was O(entries x
            // wanted) over the whole pak — and it re-matched
            // case-variant duplicates the dedupe had already
            // rejected, collecting them twice.
            let wanted: crate::util::FastSet<String> = wanted.into_iter().collect();
            let Ok(entries) = crate::pak::read_entries_filtered(pak, |name| wanted.contains(name))
            else {
                return Vec::new();
            };
            entries
                .into_iter()
                .filter_map(|entry| {
                    let text = String::from_utf8_lossy(&entry.data);
                    EntityDef::parse(&text, entry.name, None, Some(pak.to_path_buf()))
                })
                .collect()
        },
    );
    entities.sort_by_cached_key(|e| e.name.to_lowercase());
    entities
}

/// Starter Lua for a new entity class, following the vanilla shape:
/// a class table with `Properties`, `Client`/`Server` tables, and the
/// usual lifecycle callbacks. Non-identifier characters in the class
/// name are replaced so the template always parses.
#[must_use]
pub fn entity_script_template(entity_name: &str) -> String {
    let class: String = entity_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let class = if class
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        class
    } else {
        format!("_{class}")
    };
    format!(
        "-- {entity_name} entity class. Properties show up in the editor;\n\
         -- the .ent file (Entities/{entity_name}.ent) points here.\n\n\
         {class} =\n\
         {{\n    \
         Properties =\n    \
         {{\n        \
         bEnabled = true,\n        \
         object_Model = \"\",\n    \
         }},\n\n    \
         Client = {{}},\n    \
         Server = {{}},\n\
         }}\n\n\
         function {class}:OnInit()\n    \
         self:OnReset()\n\
         end\n\n\
         function {class}:OnReset()\n\
         end\n\n\
         function {class}:OnPropertyChange()\n    \
         self:OnReset()\n\
         end\n"
    )
}

#[cfg(test)]
mod tests {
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
        assert!(
            EntityDef::parse("<Entity Script=\"a.lua\"/>", "x.ent".into(), None, None).is_none()
        );
        assert!(EntityDef::parse("not xml", "x.ent".into(), None, None).is_none());
    }

    #[test]
    fn unedited_render_is_byte_exact_edited_render_warns() {
        // CRLF, no trailing newline, comment, child element,
        // Invisible="true": all survive an unedited render;
        // an edited render is canonical and lossy names the
        // drops instead of losing them silently.
        let text = "<!-- helper -->\r\n<Entity Name=\"Area\" Invisible=\"true\">\r\n\t<Child X=\"1\"/>\r\n</Entity>";
        let mut def = EntityDef::parse(text, "Entities/Area.ent".into(), None, None).unwrap();
        assert!(def.is_unedited());
        assert_eq!(def.render(), text);
        let lossy = def.lossy_warnings().join("; ");
        assert!(lossy.contains("comment"), "{lossy}");
        assert!(lossy.contains("CRLF"), "{lossy}");
        assert!(lossy.contains("child elements"), "{lossy}");
        def.invisible = false;
        assert!(!def.is_unedited());
        let rendered = def.render();
        assert!(rendered.starts_with("<Entity\n"), "{rendered}");
        assert!(!rendered.contains("Child"), "{rendered}");
        // Reverting the edit restores byte-exactness.
        def.invisible = true;
        assert_eq!(def.render(), text);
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
}
