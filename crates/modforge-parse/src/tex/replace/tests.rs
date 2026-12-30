use super::*;
use std::fs;

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("modforge-replace-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn png(path: &Path, w: u32, h: u32, alpha: u8) {
    let rgba: Vec<u8> = (0..w * h)
        .flat_map(|i| [(i % 251) as u8, 90, 40, alpha])
        .collect();
    image::RgbaImage::from_raw(w, h, rgba)
        .unwrap()
        .save(path)
        .unwrap();
}

#[test]
fn plan_names_writes_overwrites_and_stale_then_apply_backs_up() {
    let dir = tmp("stale");
    let dest = dir.join("rock_dif.dds");
    // Existing larger split set + alpha companion.
    for suffix in ["", ".1", ".2", ".a", ".1a"] {
        fs::write(dir.join(format!("rock_dif.dds{suffix}")), b"old").unwrap();
    }
    let input = dir.join("new.png");
    png(&input, 128, 128, 255);
    let plan = plan_replace(&ReplaceRequest {
        input,
        dest_base: dest.clone(),
        existing_split: true,
        shape: SetShape::MatchExisting,
        profile: None,
        separate_gloss: false,
        backup_dir: dir.join("backup"),
        extra_removals: Vec::new(),
    })
    .unwrap();
    assert!(plan.split);
    assert_eq!(plan.profile, FormatProfile::Diffuse, "by dest suffix");
    assert!(!plan.profile_manual);
    // 128px split: main + .1; opaque input has no alpha, so
    // .2/.a/.1a are stale removals, main/.1 overwrites.
    let removal_names: Vec<String> = plan
        .removals
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        removal_names,
        ["rock_dif.dds.1a", "rock_dif.dds.2", "rock_dif.dds.a"]
    );
    assert_eq!(plan.overwrites.len(), 2);
    let described = plan.describe();
    assert!(described.contains("rock_dif.dds.2"), "{described}");
    assert!(described.contains("backed up"), "{described}");
    // Nothing written before apply.
    assert_eq!(fs::read(&dest).unwrap(), b"old");

    let outcome = apply_replace(&plan).unwrap();
    assert_eq!(outcome.written.len(), 2);
    assert_eq!(outcome.removed.len(), 3);
    assert!(!dir.join("rock_dif.dds.2").exists());
    assert!(!dir.join("rock_dif.dds.a").exists());
    let backup = outcome.backup_dir.unwrap();
    assert_eq!(fs::read(backup.join("rock_dif.dds")).unwrap(), b"old");
    assert_eq!(fs::read(backup.join("rock_dif.dds.2")).unwrap(), b"old");
    // The new set loads as a texture.
    let tex = crate::tex::kcd::load(&dest).unwrap();
    assert_eq!(tex.color.get_width(), 128);
}

#[test]
fn combined_shape_and_manual_profile_and_alpha() {
    let dir = tmp("combined");
    let dest = dir.join("thing.dds");
    fs::write(&dest, b"old").unwrap();
    fs::write(dir.join("thing.dds.1"), b"stale").unwrap();
    let input = dir.join("pic.png");
    png(&input, 128, 128, 128);
    let plan = plan_replace(&ReplaceRequest {
        input,
        dest_base: dest,
        existing_split: true,
        shape: SetShape::Combined,
        profile: Some(FormatProfile::Normal),
        separate_gloss: false,
        backup_dir: dir.join("backup"),
        extra_removals: Vec::new(),
    })
    .unwrap();
    assert!(!plan.split);
    assert!(plan.profile_manual);
    assert_eq!(plan.target_label, "BC5");
    let names: Vec<String> = plan
        .writes
        .iter()
        .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["thing.dds", "thing.dds.a"]);
    assert_eq!(plan.removals, [dir.join("thing.dds.1")]);
    apply_replace(&plan).unwrap();
    assert!(!dir.join("thing.dds.1").exists());
    assert!(dir.join("thing.dds.a").exists());
}

#[test]
fn fresh_destination_has_no_backup_and_case_variant_rewrites_in_place() {
    let dir = tmp("fresh");
    let input = dir.join("in.tga");
    png(&dir.join("in.png"), 32, 32, 255);
    // TGA input through the same decoder.
    let rgba: Vec<u8> = (0..32 * 32).flat_map(|_| [10, 20, 30, 255]).collect();
    image::RgbaImage::from_raw(32, 32, rgba)
        .unwrap()
        .save(&input)
        .unwrap();
    let dest = dir.join("fresh_dif.dds");
    let plan = plan_replace(&ReplaceRequest {
        input: input.clone(),
        dest_base: dest.clone(),
        existing_split: false,
        shape: SetShape::MatchExisting,
        profile: None,
        separate_gloss: false,
        backup_dir: dir.join("backup"),
        extra_removals: Vec::new(),
    })
    .unwrap();
    assert!(!plan.split, "no existing parts = combined");
    assert!(plan.overwrites.is_empty() && plan.removals.is_empty());
    let outcome = apply_replace(&plan).unwrap();
    assert!(outcome.backup_dir.is_none());
    assert!(dest.exists());

    // Case-variant member is rewritten at its own path.
    let dir2 = tmp("case");
    fs::write(dir2.join("Rock_DIF.DDS"), b"old").unwrap();
    let plan = plan_replace(&ReplaceRequest {
        input,
        dest_base: dir2.join("rock_dif.dds"),
        existing_split: false,
        shape: SetShape::Combined,
        profile: None,
        separate_gloss: false,
        backup_dir: dir2.join("backup"),
        extra_removals: Vec::new(),
    })
    .unwrap();
    assert_eq!(plan.writes[0].0, dir2.join("Rock_DIF.DDS"));
    assert_eq!(plan.overwrites, [dir2.join("Rock_DIF.DDS")]);
}

#[test]
fn shape_resolution() {
    assert!(SetShape::MatchExisting.is_split(true));
    assert!(!SetShape::MatchExisting.is_split(false));
    assert!(SetShape::Split.is_split(false));
    assert!(!SetShape::Combined.is_split(true));
}
