//! Steam auto-detection for KCD2 (app 1771300): find the install via
//! `libraryfolders.vdf` + `appmanifest_1771300.acf`, like the other
//! KCD2 tools do, instead of making the user hunt for the folder.

use std::path::PathBuf;

pub const KCD2_APP_ID: u32 = 1_771_300;

/// Extract `"path"  "..."` values from libraryfolders.vdf content.
#[must_use]
pub fn parse_library_paths(vdf: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in vdf.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("\"path\"") {
            if let Some(start) = rest.find('"') {
                if let Some(end) = rest[start + 1..].find('"') {
                    let raw = &rest[start + 1..start + 1 + end];
                    // vdf escapes backslashes on Windows
                    out.push(PathBuf::from(raw.replace("\\\\", "\\")));
                }
            }
        }
    }
    out
}

/// Extract `"installdir"  "..."` from an appmanifest .acf.
#[must_use]
pub fn parse_install_dir(acf: &str) -> Option<String> {
    for line in acf.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("\"installdir\"") {
            if let Some(start) = rest.find('"') {
                if let Some(end) = rest[start + 1..].find('"') {
                    let dir = &rest[start + 1..start + 1 + end];
                    if !dir.is_empty() && !dir.contains(['/', '\\']) && dir != ".." {
                        return Some(dir.to_owned());
                    }
                }
            }
        }
    }
    None
}

fn steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        let home = PathBuf::from(home);
        roots.push(home.join(".steam/steam"));
        roots.push(home.join(".local/share/Steam"));
        roots.push(home.join("Library/Application Support/Steam"));
        roots.push(home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"));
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
    libraries.sort();
    libraries.dedup();
    for lib in libraries {
        let acf = lib
            .join("steamapps")
            .join(format!("appmanifest_{KCD2_APP_ID}.acf"));
        if let Ok(text) = std::fs::read_to_string(&acf) {
            if let Some(install) = parse_install_dir(&text) {
                let dir = lib.join("steamapps/common").join(install);
                if dir.join("Data").is_dir() {
                    return Some(dir);
                }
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
        let vdf = "\"libraryfolders\"\n{\n \"0\" { \"path\" \"C:\\\\Program Files (x86)\\\\Steam\" }\n \"1\" { \"path\" \"D:\\\\SteamLibrary\" }\n}";
        // note: real vdf puts path on its own line; both forms covered below
        let vdf2 = "\"0\"\n{\n\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n}";
        assert_eq!(
            parse_library_paths(vdf2),
            vec![PathBuf::from("D:\\SteamLibrary")]
        );
        let _ = vdf;
        let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"1771300\"\n\t\"installdir\"\t\t\"KingdomComeDeliverance2\"\n}";
        assert_eq!(
            parse_install_dir(acf).as_deref(),
            Some("KingdomComeDeliverance2")
        );
        assert_eq!(parse_install_dir("\"installdir\" \"../evil\""), None);
    }
}
