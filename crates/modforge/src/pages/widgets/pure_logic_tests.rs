//! Tests for `widgets` (split out of `widgets.rs` for readability).

use super::{
    cfg_format_number, cfg_line_matches, cfg_numeric_step, kind_count, selectable_text_label,
    stepped_pos, truncate_ellipsis,
};
use modforge_core::cfg::{CfgLine, CfgLineAnalysis, DuplicateState};

#[test]
fn stepped_pos_clamps_and_starts_at_ends() {
    assert_eq!(stepped_pos(None, 0, true), None);
    assert_eq!(stepped_pos(None, 3, true), Some(0));
    assert_eq!(stepped_pos(None, 3, false), Some(2));
    assert_eq!(stepped_pos(Some(0), 3, false), Some(0));
    assert_eq!(stepped_pos(Some(2), 3, true), Some(2));
    assert_eq!(stepped_pos(Some(1), 3, true), Some(2));
    assert_eq!(stepped_pos(Some(1), 3, false), Some(0));
}

#[test]
fn kind_count_shape_is_shown_over_total() {
    assert_eq!(kind_count(3, 10, "files"), "3 / 10 files");
    assert_eq!(kind_count(0, 0, "scripts"), "0 / 0 scripts");
}

fn analysis() -> CfgLineAnalysis {
    CfgLineAnalysis {
        duplicate: DuplicateState::Unique,
        empty_value: false,
        commented_key: None,
        in_block_comment: false,
    }
}

#[test]
fn cfg_line_matches_setting_bind_raw_and_case() {
    let setting = CfgLine::Setting {
        key: "r_Width".into(),
        value: "1920".into(),
        comment: Some("képernyő".into()),
    };
    assert!(cfg_line_matches(&setting, &analysis(), "r_width"));
    assert!(cfg_line_matches(&setting, &analysis(), "1920"));
    assert!(cfg_line_matches(&setting, &analysis(), "KÉPERNYŐ"));
    assert!(!cfg_line_matches(&setting, &analysis(), "height"));
    let bind = CfgLine::Bind {
        key: "f9".into(),
        command: "save".into(),
        comment: None,
    };
    assert!(cfg_line_matches(&bind, &analysis(), "bind f9"));
    assert!(!cfg_line_matches(&bind, &analysis(), "load"));
    let raw = CfgLine::Raw("; just a comment ő".into());
    assert!(cfg_line_matches(&raw, &analysis(), "comment"));
    assert!(!cfg_line_matches(&raw, &analysis(), "setting"));
}

#[test]
fn truncate_ellipsis_borrows_when_it_fits() {
    use std::borrow::Cow;
    // Exactly `limit` chars fits; one more truncates.
    assert!(matches!(
        truncate_ellipsis("őőő".into(), 3, 3),
        Cow::Borrowed("őőő")
    ));
    assert_eq!(truncate_ellipsis("őőőő".into(), 3, 3), "őőő…");
    assert_eq!(truncate_ellipsis("abcdef".into(), 5, 4), "abcd…");
    assert_eq!(truncate_ellipsis("".into(), 5, 4), "");
    // Owned input that fits comes back without a copy.
    assert!(matches!(
        truncate_ellipsis(Cow::Owned("abc".to_owned()), 5, 4),
        Cow::Owned(_)
    ));
}

#[test]
fn cfg_numeric_step_scales_with_decimals() {
    assert_eq!(cfg_numeric_step("5"), 1.0);
    assert_eq!(cfg_numeric_step("-3"), 1.0);
    assert_eq!(cfg_numeric_step("1.5"), 0.1);
    assert_eq!(cfg_numeric_step(" 0.25 "), 0.01);
    assert_eq!(cfg_numeric_step("0.1234567"), 0.000_001); // capped
    assert_eq!(cfg_numeric_step("1."), 1.0);
    assert_eq!(cfg_numeric_step("abc"), 1.0);
    assert_eq!(cfg_numeric_step(""), 1.0);
}

#[test]
fn cfg_format_number_trims() {
    assert_eq!(cfg_format_number(5.0), "5");
    assert_eq!(cfg_format_number(-2.5), "-2.5");
    assert_eq!(cfg_format_number(0.1 + 0.2), "0.3");
    assert_eq!(cfg_format_number(1.0 / 3.0), "0.333333");
}

#[test]
fn selectable_text_label_senses_drag_for_selection() {
    // Files/Textures detail paths: the label must take
    // drag input (text selection), unlike the painted
    // truncated label it replaced (hover only).
    let sense = std::rc::Rc::new(std::cell::Cell::new(egui::Sense::hover()));
    let captured = std::rc::Rc::clone(&sense);
    let mut harness = egui_kittest::Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            captured.set(
                selectable_text_label(
                    ui,
                    "Data.pak:Libs/Tables/perk.xml",
                    14.0,
                    egui::Color32::WHITE,
                )
                .sense,
            );
        });
    harness.run_steps(1);
    assert!(
        sense.get().senses_drag(),
        "selectable label senses drag: {:?}",
        sense.get()
    );
}
