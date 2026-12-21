//! Tests for `steam` (split out of `steam.rs` for readability).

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
