//! Tests for `framework_authoring`.

use super::*;
use crate::util::temp_dir as temp;

fn ctx() -> AuthoringContext {
    AuthoringContext {
        shipped: [
            "soundframework/bell_1.ogg",
            "localization/english/dialog/my_mod/hello_01.ogg",
        ]
        .iter()
        .map(ToString::to_string)
        .collect(),
        defined_keys: ["hello_01".to_owned()].into_iter().collect(),
        voice_recordings: ["english/dialog/my_mod/hello_01.ogg".to_owned()]
            .into_iter()
            .collect(),
        mod_id: Some("my_mod".to_owned()),
    }
}

fn authored(path: &str, text: &str) -> AuthoredFile {
    AuthoredFile {
        path: path.to_owned(),
        origin: "loose".to_owned(),
        bytes: text.as_bytes().to_vec(),
    }
}

#[test]
fn sound_pack_clean_and_problems() {
    let clean = authored(
        "SoundFramework/pack.ini",
        "[my_mod_bell]\nFiles = bell_1.ogg\nBus = world\nVolume = 0.8\n\n\
         [my_mod_hello]\nVoice = Localization/dialog/my_mod/hello_01\n\
         TextKey = hello_01\nSpeaker = soul_ui_name_guard\nDisplay = subtitle\nMood = happy\n",
    );
    assert_eq!(check_authored(&[clean], &ctx()), Vec::new());

    let bad = authored(
        "SoundFramework/pack.ini",
        "[bad section!]\nFiles = missing.ogg, ../escape.ogg, song.txt\nBus = nowhere\n\
         Space = 4d\nVolume = 9\nMinDistance = 50\nMaxDistance = 10\nBogus = 1\n\n\
         [line]\nVoice = Localization/dialog/my_mod/gone_01.ogg\nTextKey = undefined_key, extra\n\
         Display = sideways\nMood = furious\nMoodStrength = 3\n\n\
         [mood1]\nPoses = brows:9, L_browsLowerer:0.5\n",
    );
    let problems = check_authored(&[bad], &ctx());
    let details: Vec<&str> = problems.iter().map(|p| p.detail.as_str()).collect();
    for needle in [
        "section names may contain",
        "missing.ogg not found",
        "escapes the pack folder",
        "not WAV/OGG/MP3/FLAC",
        "Bus = \"nowhere\"",
        "Space = \"4d\"",
        "Volume = 9 is outside",
        "MinDistance 50 exceeds MaxDistance 10",
        "unknown key Bogus",
        "carries the .ogg extension",
        "recording Localization/dialog/my_mod/gone_01.ogg not found",
        "TextKey names 2 key(s) for 1 take(s)",
        "TextKey undefined_key is not defined",
        "Display = \"sideways\"",
        "Mood = furious is not a default mood",
        "MoodStrength = 3 is outside",
        "does not start with C_/L_/R_",
    ] {
        assert!(
            details.iter().any(|d| d.contains(needle)),
            "missing {needle:?} in {details:?}"
        );
    }
}

#[test]
fn animation_shapes_and_suffix() {
    let swaps = authored(
        "Animations/Mannequin/ADB/clipswaps__other.xml",
        "<ClipSwaps><Swap from=\"a\" to=\"a\"/><Swap from=\"a\" to=\"b\"/><Nope/></ClipSwaps>",
    );
    let defs = authored(
        "Animations/Mannequin/ADB/kcd_male_controllerdefs__my_mod.xml",
        "<ControllerDef><FragmentDefs><MotionIdle scopes=\"FullBody\">\
         <Override Mode=\"bogus\"/></MotionIdle></FragmentDefs><Wat/></ControllerDef>",
    );
    let problems = check_authored(&[swaps, defs], &ctx());
    let details: Vec<&str> = problems.iter().map(|p| p.detail.as_str()).collect();
    for needle in [
        "patch suffix is other, modid is my_mod",
        "swaps a clip for itself",
        "from a given twice",
        "only <Swap",
        "Mode=\"bogus\"",
        "names no tags/fragTags",
        "<Wat> inside <ControllerDef>",
    ] {
        assert!(
            details.iter().any(|d| d.contains(needle)),
            "missing {needle:?} in {details:?}"
        );
    }
    assert!(problems.iter().all(|p| p.animation));
}

#[test]
fn scaffold_refuses_overwrite() {
    let dir = temp("fw-scaffold");
    let dest = scaffold_sound_pack(&dir, "my_mod").unwrap();
    assert!(dest.ends_with("SoundFramework/my_mod_sounds.ini"));
    let text = std::fs::read_to_string(&dest).unwrap();
    assert!(text.contains("[my_mod_bell]"));
    scaffold_sound_pack(&dir, "my_mod").unwrap_err();
}

const VANILLA: &str = "<AnimDB><FragmentList>\
    <MotionIdle><Fragment GUID=\"g1\" Tags=\"player\"><AnimLayer><Animation name=\"idle\"/></AnimLayer></Fragment>\
    <Fragment GUID=\"g2\" Tags=\"player+reading\"><AnimLayer><Animation name=\"read\"/></AnimLayer></Fragment></MotionIdle>\
    <Door><Fragment GUID=\"g3\" Tags=\"\"><AnimLayer><Animation name=\"door\"/></AnimLayer></Fragment></Door>\
    </FragmentList></AnimDB>";

#[test]
fn adb_patch_only_changes() {
    let vanilla = AnimDb::parse(VANILLA.as_bytes()).unwrap();
    // Identical: empty patch.
    assert!(adb_patch(&vanilla, &vanilla).is_empty());
    let modified = AnimDb::parse(
        VANILLA
            .replace("name=\"idle\"", "name=\"my_idle\"")
            .replace(
                "<Fragment GUID=\"g2\" Tags=\"player+reading\"><AnimLayer><Animation name=\"read\"/></AnimLayer></Fragment>",
                "",
            )
            .as_bytes(),
    )
    .unwrap();
    let patch = adb_patch(&vanilla, &modified);
    assert_eq!(patch.changed_options, 1);
    assert_eq!(patch.removed_options, 1);
    let text = patch.db.serialize();
    assert!(text.contains("my_idle"), "{text}");
    assert!(text.contains("Mode=\"remove\""), "{text}");
    assert!(!text.contains("door"), "unchanged group omitted: {text}");
    // Round-trips.
    assert_eq!(AnimDb::parse(text.as_bytes()).unwrap(), patch.db);
    assert_eq!(
        adb_patch_name("Animations/Mannequin/ADB/kcd_male_database.adb", "my_mod"),
        "kcd_male_database__my_mod.adb"
    );
}
