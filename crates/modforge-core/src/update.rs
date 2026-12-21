//! Update checker: GitHub latest release, notify at most once per
//! version, opt-out via `enabled=false` or `MODFORGE_NO_UPDATE_CHECK=1`.
//! Behind the default-on `update-check` cargo feature; without it
//! [`fetch_latest`] is a no-op and no TLS stack is linked.

use crate::props::Properties;
use std::path::Path;

pub const REPO: &str = "NukuHack/ModForge";

/// Release builds get the version from CI (`MODFORGE_VERSION`); local/dev
/// builds report `dev`, which never triggers an update notice.
#[must_use]
pub fn app_version() -> &'static str {
    match option_env!("MODFORGE_VERSION") {
        Some(v) if !v.trim().is_empty() => v,
        _ => "dev",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub url: String,
}

#[must_use]
pub fn parse_version(s: &str) -> Option<Vec<u64>> {
    let s = s.trim();
    let s = s.strip_prefix('v').unwrap_or(s);
    let mut parts = Vec::new();
    for part in s.split('.').take(4) {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            break;
        }
        parts.push(digits.parse::<u64>().ok()?);
        if digits.len() != part.len() {
            break; // suffix like -rc1 ends the version
        }
    }
    (!parts.is_empty()).then_some(parts)
}

#[must_use]
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (Some(a), Some(b)) = (parse_version(candidate), parse_version(current)) else {
        return false;
    };
    fn pad(v: &[u64], len: usize) -> impl Iterator<Item = u64> + '_ {
        v.iter().copied().chain(std::iter::repeat(0)).take(len)
    }
    let len = a.len().max(b.len());
    pad(&a, len).cmp(pad(&b, len)) == std::cmp::Ordering::Greater
}

pub fn parse_github_release(json: &str) -> Option<Release> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let tag = value.get("tag_name")?.as_str()?.to_owned();
    // Only ever show/open URLs on this repo: html_url comes from the
    // network, and a compromised/mocked API response must not turn
    // the update notice into a link to somewhere else. Anything
    // unexpected falls back to the canonical releases page.
    let fallback = format!("https://github.com/{REPO}/releases/latest");
    let url = value
        .get("html_url")
        .and_then(|v| v.as_str())
        .filter(|u| u.starts_with(&format!("https://github.com/{REPO}/")))
        .map_or(fallback, str::to_owned);
    Some(Release { tag, url })
}

/// ureq is built without a bundled crypto provider (aws-lc needs
/// cmake/nasm on Windows); install the ring provider once.
/// No-op without the `update-check` feature (nothing to provide for).
#[cfg(feature = "update-check")]
pub fn ensure_crypto_provider() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        #[allow(
            deprecated,
            reason = "ring provider: no post-quantum, fine for two GETs"
        )]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[cfg(not(feature = "update-check"))]
pub const fn ensure_crypto_provider() {}

/// The one plain-text GET (update check + workshop titles):
/// UA, 10 s global timeout, 200-only, body as text.
#[cfg(feature = "update-check")]
#[must_use]
pub(crate) fn get_text(url: &str, accept: Option<&str>) -> Option<String> {
    ensure_crypto_provider();
    let mut req = ureq::get(url).header("User-Agent", "ModForge");
    if let Some(accept) = accept {
        req = req.header("Accept", accept);
    }
    let mut resp = req
        .config()
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .build()
        .call()
        .ok()?;
    if resp.status().as_u16() != 200 {
        return None;
    }
    resp.body_mut().read_to_string().ok()
}

#[cfg(feature = "update-check")]
#[must_use]
pub fn fetch_latest() -> Option<Release> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    parse_github_release(&get_text(&url, Some("application/vnd.github+json"))?)
}

/// Built without the `update-check` feature: never any network call.
#[cfg(not(feature = "update-check"))]
#[must_use]
pub const fn fetch_latest() -> Option<Release> {
    None
}

/// `MODFORGE_NO_UPDATE_CHECK=1`/`true` in the environment: wins over
/// the persisted opt-out, so the Settings toggle is inert while set.
#[must_use]
pub fn env_disabled() -> bool {
    std::env::var("MODFORGE_NO_UPDATE_CHECK")
        .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// Persisted opt-out only (`enabled` in the state file; missing =
/// enabled by default). The environment
/// override is separate: see [`env_disabled`].
#[must_use]
pub fn enabled(state_file: &Path) -> bool {
    Properties::load(state_file)
        .get("enabled")
        .is_none_or(|v| v.eq_ignore_ascii_case("true"))
}

/// Persist the opt-out immediately, preserving other state keys
/// (`lastNotified`) so re-enabling does not re-notify old versions.
pub fn set_enabled(state_file: &Path, enabled: bool) -> crate::error::Result<()> {
    let mut state = Properties::load(state_file);
    state.set("enabled", if enabled { "true" } else { "false" });
    state.save(
        state_file,
        "ModForge update check (set enabled=false to turn it off)",
    )
}

/// Check with an injectable fetcher; never fails. Returns the release only
/// when newer than `current` and not already notified (state saved first).
pub fn check(
    state_file: &Path,
    current: &str,
    fetcher: &dyn Fn() -> Option<Release>,
) -> Option<Release> {
    if env_disabled() {
        return None;
    }
    let mut state = Properties::load(state_file);
    if !state
        .get("enabled")
        .is_none_or(|v| v.eq_ignore_ascii_case("true"))
    {
        return None;
    }
    let release = fetcher()?;
    if !is_newer(&release.tag, current) || state.get("lastNotified") == Some(release.tag.as_str()) {
        return None;
    }
    state.set("lastNotified", release.tag.clone());
    if state.get("enabled").is_none() {
        state.set("enabled", "true");
    }
    // Best-effort "already notified" marker; failing to save it
    // only means the update notice may repeat next start.
    let _ = state.save(
        state_file,
        "ModForge update check (set enabled=false to turn it off)",
    );
    Some(release)
}

#[cfg(test)]
mod tests {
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
}
