//! Tests for `update` (split out of `update.rs` for readability).

use super::*;

#[test]
fn versions() {
    assert!(is_newer("v0.5.12", "0.5.11"));
    assert!(is_newer("v0.6", "0.5.99"));
    assert!(!is_newer("v0.5.12-rc1", "0.5.12"));
    assert!(!is_newer("v1.0", "dev"));
    assert!(!is_newer("nightly", "0.1"));
    assert!(!is_newer("v0.5", "0.5.0"));
}

#[test]
fn steam_news_game_version() {
    let json = r#"{"appnews":{"newsitems":[
        {"title":"Legacy of the Forge DLC out now","contents":"50% off"},
        {"title":"Patch 1.5.6 Notes","contents":"fixes","tags":["patchnotes"]},
        {"title":"Hotfix 1.5.5","contents":"older"}
    ]}}"#;
    assert_eq!(
        parse_steam_news_game_version(json).as_deref(),
        Some("1.5.6")
    );
    let body_only = r#"{"appnews":{"newsitems":[
        {"title":"Update notes","contents":"Version 1.5.2 is live, 100.25 fixed"}
    ]}}"#;
    assert_eq!(
        parse_steam_news_game_version(body_only).as_deref(),
        Some("1.5.2")
    );
    assert_eq!(parse_steam_news_game_version("{}"), None);
    assert_eq!(parse_steam_news_game_version("nope"), None);
}

#[test]
fn notify_once_and_opt_out() {
    let dir = crate::util::temp_dir("update");
    let state = dir.join("update-check.properties");
    let fetcher = || {
        Some(Release {
            tag: "v9.9.9".into(),
            url: "https://example.invalid".into(),
        })
    };
    assert!(check(&state, "0.5.0", &fetcher).is_some());
    assert!(check(&state, "0.5.0", &fetcher).is_none()); // once per version
    std::fs::write(&state, "enabled=false\n").unwrap();
    assert!(check(&state, "0.5.0", &fetcher).is_none());
    // Settings toggle: default on, persists, keeps lastNotified.
    let state2 = dir.join("toggle.properties");
    assert!(enabled(&state2), "missing file = enabled");
    set_enabled(&state2, false).unwrap();
    assert!(!enabled(&state2));
    std::fs::write(&state2, "enabled=false\nlastNotified=v9.9.9\n").unwrap();
    set_enabled(&state2, true).unwrap();
    assert!(enabled(&state2));
    assert!(
        check(&state2, "0.5.0", &fetcher).is_none(),
        "lastNotified survived the toggle"
    );
    assert!(parse_github_release("{}").is_none());
    // html_url is only trusted on this repo; anything else
    // falls back to the canonical releases page.
    let fallback = "https://github.com/NukuHack/ModForge/releases/latest";
    for hostile in [
        r#"{"tag_name":"v1","html_url":"https:\/\/x"}"#,
        r#"{"tag_name":"v1","html_url":"https:\/\/github.com\/evil\/ModForge\/releases\/v1"}"#,
        r#"{"tag_name":"v1","html_url":"https:\/\/github.com.evil.example\/NukuHack\/ModForge\/"}"#,
        r#"{"tag_name":"v1","html_url":"http:\/\/github.com\/NukuHack\/ModForge\/releases\/v1"}"#,
        r#"{"tag_name":"v1"}"#,
    ] {
        assert_eq!(parse_github_release(hostile).unwrap().url, fallback);
    }
    assert_eq!(
        parse_github_release(
            r#"{"tag_name":"v1","html_url":"https:\/\/github.com\/NukuHack\/ModForge\/releases\/tag\/v1"}"#
        )
        .unwrap()
        .url,
        "https://github.com/NukuHack/ModForge/releases/tag/v1"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
