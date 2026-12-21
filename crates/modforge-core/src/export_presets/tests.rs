//! Tests for `export_presets`.

use super::*;

#[test]
fn presets_round_trip_and_preserve_unknown_keys() {
    let dir = crate::util::temp_dir("export-presets");
    // Missing file = empty set.
    assert!(ExportPresets::load(&dir).unwrap().presets.is_empty());
    // Hand-written file with unknown keys at both levels.
    std::fs::write(
        ExportPresets::path_in(&dir),
        r#"{"futureTop": 1, "presets": {"release": {"mod": "my_mod", "allowGameRunning": true, "futureField": "x"}}}"#,
    )
    .unwrap();
    let mut presets = ExportPresets::load(&dir).unwrap();
    let release = &presets.presets["release"];
    assert_eq!(release.mod_id, "my_mod");
    assert!(release.allow_game_running);
    assert!(!release.allow_incomplete_load);
    presets.presets.insert(
        "beta".to_owned(),
        ExportPreset {
            mod_id: "other_mod".to_owned(),
            allow_incomplete_load: true,
            ..Default::default()
        },
    );
    presets.save(&dir).unwrap();
    let reloaded = ExportPresets::load(&dir).unwrap();
    assert_eq!(reloaded, presets, "unknown keys survive a save");
    let text = std::fs::read_to_string(ExportPresets::path_in(&dir)).unwrap();
    assert!(
        text.contains("futureTop") && text.contains("futureField"),
        "{text}"
    );
    // Sorted listing order.
    let names: Vec<&str> = reloaded.presets.keys().map(String::as_str).collect();
    assert_eq!(names, ["beta", "release"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn malformed_presets_error_never_silently_empty() {
    let dir = crate::util::temp_dir("export-presets-bad");
    for bad in [
        "not json",
        r#"{"presets": []}"#,
        r#"{"presets": {"x": {"allowGameRunning": true}}}"#,
        r#"{"presets": {"x": {"mod": 3}}}"#,
        r#"{"presets": {"x": {"mod": "m", "allowGameRunning": "yes"}}}"#,
    ] {
        std::fs::write(ExportPresets::path_in(&dir), bad).unwrap();
        let err = ExportPresets::load(&dir).unwrap_err().to_string();
        assert!(err.contains("malformed"), "{bad}: {err}");
    }
    assert!(preset_name_valid("release-1.5"));
    assert!(!preset_name_valid(""));
    assert!(!preset_name_valid(" padded"));
    assert!(!preset_name_valid("a\tb"));
    let _ = std::fs::remove_dir_all(&dir);
}
