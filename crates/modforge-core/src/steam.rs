//! Steam auto-detection for KCD2 (app 1771300): find the install via
//! `libraryfolders.vdf` + `appmanifest_1771300.acf`, like the other
//! KCD2 tools do, instead of making the user hunt for the folder.

use std::path::PathBuf;

pub const KCD2_APP_ID: u32 = 1_771_300;
/// Same id as text (workshop paths, steam:// URLs).
pub const KCD2_APP_ID_STR: &str = "1771300";

/// `"key"  "value"` on a trimmed line -> the value.
fn quoted_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.trim().strip_prefix(key)?;
    let start = rest.find('"')? + 1;
    let end = rest[start..].find('"')?;
    Some(&rest[start..start + end])
}

/// Extract `"path"  "..."` values from libraryfolders.vdf content.
#[must_use]
pub fn parse_library_paths(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(|line| quoted_value(line, "\"path\""))
        // An empty path would probe `steamapps/` relative
        // to the working directory — a bogus detection.
        .filter(|raw| !raw.is_empty())
        // vdf escapes backslashes on Windows
        .map(|raw| PathBuf::from(raw.replace("\\\\", "\\")))
        .collect()
}

/// Extract `"installdir"  "..."` from an appmanifest .acf.
#[must_use]
pub fn parse_install_dir(acf: &str) -> Option<String> {
    acf.lines()
        .filter_map(|line| quoted_value(line, "\"installdir\""))
        // One plain folder name only: "." would resolve to
        // `steamapps/common` itself, a drive-relative
        // `C:evil` escapes the common folder on Windows.
        .find(|dir| {
            !dir.is_empty() && !dir.contains(['/', '\\', ':']) && !matches!(*dir, "." | "..")
        })
        .map(str::to_owned)
}

fn steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        let home = PathBuf::from(home);
        roots.extend(
            [
                ".steam/steam",
                ".local/share/Steam",
                "Library/Application Support/Steam",
                ".var/app/com.valvesoftware.Steam/.local/share/Steam",
            ]
            .map(|rel| home.join(rel)),
        );
    }
    #[cfg(target_os = "windows")]
    {
        for var in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Ok(p) = std::env::var(var) {
                roots.push(PathBuf::from(p).join("Steam"));
            }
        }
    }
    roots
}

/// Find the KCD2 install directory via Steam libraries, if present.
#[must_use]
pub fn detect_game_dir() -> Option<PathBuf> {
    let mut libraries = Vec::new();
    for root in steam_roots() {
        libraries.push(root.clone());
        let vdf = root.join("steamapps/libraryfolders.vdf");
        if let Ok(text) = std::fs::read_to_string(&vdf) {
            libraries.extend(parse_library_paths(&text));
        }
    }
    // Dedupe preserving discovery order: libraryfolders
    // order is Steam's priority, and sorting alphabetically
    // could pick a secondary library's install over the
    // primary one when both have the game.
    let mut seen = crate::util::FastSet::default();
    let libraries: Vec<PathBuf> = libraries
        .into_iter()
        .filter(|lib| seen.insert(lib.clone()))
        .collect();
    for lib in libraries {
        let acf = lib
            .join("steamapps")
            .join(format!("appmanifest_{KCD2_APP_ID}.acf"));
        let install = std::fs::read_to_string(&acf)
            .ok()
            .and_then(|text| parse_install_dir(&text));
        if let Some(install) = install {
            let dir = lib.join("steamapps/common").join(install);
            if dir.join("Data").is_dir() {
                return Some(dir);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vdf_and_acf() {
        let vdf2 = "\"0\"\n{\n\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n}";
        assert_eq!(
            parse_library_paths(vdf2),
            vec![PathBuf::from("D:\\SteamLibrary")]
        );
        let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"1771300\"\n\t\"installdir\"\t\t\"KingdomComeDeliverance2\"\n}";
        assert_eq!(
            parse_install_dir(acf).as_deref(),
            Some("KingdomComeDeliverance2")
        );
        assert_eq!(parse_install_dir("\"installdir\" \"../evil\""), None);
        assert_eq!(parse_install_dir("\"installdir\" \".\""), None);
        assert_eq!(parse_install_dir("\"installdir\" \"C:evil\""), None);
        assert!(parse_library_paths("\"path\" \"\"").is_empty());
    }
}
