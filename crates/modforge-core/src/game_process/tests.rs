//! Tests for `game_process` (split out of `game_process.rs` for readability).

use super::*;

#[test]
fn process_name_matching() {
    for yes in [
        "KingdomCome.exe",
        "kingdomcome",
        "KingdomCome2.exe",
        "C:\\Steam\\KingdomComeDeliverance2\\Bin\\Win64MasterMasterSteamPGO\\KingdomCome.exe",
        "/home/u/.steam/KingdomComeDeliverance2/Bin/Win64/KingdomCome.exe",
        "\"KingdomCome.exe\"",
        "KingdomCome.Exe",
        "KingdomCome.eXe",
        "\"KingdomCome.exe\" -devmode",
        "'KingdomCome.exe' -devmode",
        "Z:\\home\\u\\KingdomCome.exe",
    ] {
        assert!(is_kcd2_process_name(yes), "{yes}");
    }
    for no in [
        "ModForge.exe",
        "KingdomComeDeliverance2",
        "steam.exe",
        "KingdomComeModding.exe",
        "",
    ] {
        assert!(!is_kcd2_process_name(no), "{no}");
    }
}

#[test]
fn tasklist_csv_fixtures() {
    // Quoted CSV, CRLF, localized session column after the name.
    let yes = "\"System Idle Process\",\"0\",\"Services\",\"0\",\"8 K\"\r\n\
               \"KingdomCome.exe\",\"1234\",\"Console\",\"1\",\"2,000,000 K\"\r\n";
    assert!(parse_tasklist_csv(yes));
    let no = "\"KingdomComeModding.exe\",\"1\",\"Console\"\r\n\
              \"ModForge.exe\",\"2\",\"Console\"\r\n";
    assert!(!parse_tasklist_csv(no));
    assert!(!parse_tasklist_csv(""));
    assert!(parse_tasklist_csv("\"KingdomCome2.Exe\",\"9\""));
}

#[test]
fn ps_and_cmdline_fixtures() {
    assert!(parse_ps_comm(
        "/sbin/launchd\n/Applications/KingdomCome.exe\n"
    ));
    assert!(!parse_ps_comm("/usr/bin/steam\nModForge\n"));
    assert!(!parse_ps_comm(""));
    // Proton: wine token, then the Z: game path, then args.
    let cmdline = b"wine64-preloader\0Z:\\Steam\\KingdomCome.exe\0-devmode\0";
    assert!(cmdline_has_game(cmdline));
    assert!(!cmdline_has_game(b"steam\0KingdomComeDeliverance2\0"));
    assert!(!cmdline_has_game(b""));
    assert!(!cmdline_has_game(&[0xff, 0xfe, 0]));
}

#[test]
fn running_check_is_best_effort() {
    // Just must not panic/hang in CI; result depends on the host.
    let _ = is_kcd2_running();
}
