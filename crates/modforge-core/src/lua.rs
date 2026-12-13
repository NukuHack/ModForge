//! Lua script support: entry point `Scripts/Mods/<modid>.lua` runs at
//! startup; sibling `<modid>_*.lua` modules load via `Script.LoadScript`.

use std::path::{Path, PathBuf};

/// A `.lua` file belonging to a mod, loose or inside a pak.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuaScript {
    /// Path inside the mod's Data mirror, e.g. `Scripts/Mods/my_mod.lua`.
    pub inner: String,
    /// Loose file on disk when present (editable in place).
    pub loose: Option<PathBuf>,
    /// Pak it was found in, when not loose.
    pub pak: Option<PathBuf>,
}

impl LuaScript {
    #[must_use]
    pub fn is_entry_point(&self, mod_id: &str) -> bool {
        self.inner
            .eq_ignore_ascii_case(&format!("Scripts/Mods/{mod_id}.lua"))
    }
    pub fn read(&self) -> std::io::Result<String> {
        if let Some(path) = &self.loose {
            return std::fs::read_to_string(path);
        }
        if let Some(pak) = &self.pak {
            let entries = crate::pak::read_entries_filtered(pak, |name| {
                name.eq_ignore_ascii_case(&self.inner)
            })
            .map_err(std::io::Error::other)?;
            if let Some(entry) = entries.into_iter().next() {
                return Ok(String::from_utf8_lossy(&entry.data).into_owned());
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "script not found",
        ))
    }
}

/// All `.lua` scripts of a mod folder: loose under `Data/` plus entries
/// inside `Data/*.pak` (loose wins on duplicate inner paths).
#[must_use]
pub fn collect_scripts(mod_folder: &Path) -> Vec<LuaScript> {
    let data = mod_folder.join("Data");
    let mut scripts: Vec<LuaScript> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut files = Vec::new();
    let _ = crate::pak::collect_files(&data, &data, &mut files);
    files.sort();
    for file in &files {
        if file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lua"))
        {
            if let Ok(rel) = file.strip_prefix(&data) {
                let inner = rel.to_string_lossy().replace('\\', "/");
                if seen.insert(inner.to_lowercase()) {
                    scripts.push(LuaScript {
                        inner,
                        loose: Some(file.clone()),
                        pak: None,
                    });
                }
            }
        }
    }
    for file in &files {
        if file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pak"))
            && file.parent() == Some(data.as_path())
        {
            if let Ok(names) = crate::pak::entry_names(file) {
                for name in names {
                    if crate::util::ends_with_ignore_case(&name, ".lua")
                        && seen.insert(name.to_lowercase())
                    {
                        scripts.push(LuaScript {
                            inner: name,
                            loose: None,
                            pak: Some(file.clone()),
                        });
                    }
                }
            }
        }
    }
    scripts.sort_by_key(|s| s.inner.to_lowercase());
    scripts
}

/// `Script.LoadScript("...")` targets referenced by a script.
#[must_use]
pub fn load_script_refs(source: &str) -> Vec<String> {
    let mut refs = Vec::new();
    for (i, _) in source.match_indices("LoadScript") {
        let rest = &source[i + "LoadScript".len()..];
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('(') else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        if let Some(end) = rest[1..].find(quote) {
            refs.push(rest[1..=end].replace('\\', "/"));
        }
    }
    refs
}

/// Cheap syntax sanity: unterminated strings/comments and unbalanced
/// block keywords. Not a full parser — catches the common breakage.
#[must_use]
pub fn syntax_problems(source: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let mut depth: i32 = 0;
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                if bytes.get(i + 2) == Some(&b'[') && bytes.get(i + 3) == Some(&b'[') {
                    if let Some(end) = source[i + 4..].find("]]") {
                        i += 4 + end + 2;
                    } else {
                        problems.push("unterminated block comment".to_owned());
                        return problems;
                    }
                } else {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                }
            }
            quote @ (b'"' | b'\'') => {
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    match bytes[i] {
                        b'\\' => i += 1,
                        b'\n' => break,
                        c if c == quote => {
                            closed = true;
                            break;
                        }
                        _ => {}
                    }
                    i += 1;
                }
                if !closed {
                    problems.push("unterminated string".to_owned());
                    return problems;
                }
                i += 1;
            }
            b'[' if bytes.get(i + 1) == Some(&b'[') => {
                if let Some(end) = source[i + 2..].find("]]") {
                    i += 2 + end + 2;
                } else {
                    problems.push("unterminated long string".to_owned());
                    return problems;
                }
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                match &source[start..i] {
                    "function" | "if" | "do" | "repeat" => depth += 1,
                    "end" | "until" => depth -= 1,
                    _ => {}
                }
                if depth < 0 {
                    problems.push(format!("unexpected 'end' at byte {start}"));
                    return problems;
                }
            }
            _ => i += 1,
        }
    }
    if depth != 0 {
        problems.push(format!("unbalanced blocks: {depth} unclosed"));
    }
    problems
}

/// Starter entry-point script for a new mod.
#[must_use]
pub fn entry_point_template(mod_id: &str, mod_name: &str) -> String {
    format!(
        "-- {mod_name} entry point. Runs once at startup, after Scripts/main.lua.\n\
         -- Load sibling modules with Script.LoadScript(\"Scripts/Mods/{mod_id}_example.lua\")\n\n\
         {mod_id} = {{}}\n\n\
         function {mod_id}.OnGameplayStarted()\n    \
         System.LogAlways(\"$5[{mod_name}] gameplay started\")\nend\n\n\
         UIAction.RegisterEventSystemListener(\n    \
         {mod_id}, \"System\", \"OnGameplayStarted\", \"OnGameplayStarted\")\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn collect_loose_and_pak_scripts() {
        let dir = std::env::temp_dir().join(format!("modforge-lua-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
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
}
