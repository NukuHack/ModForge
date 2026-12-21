//! Best-effort "is KCD2 running?" check, used to warn before export
//! or install: on Windows the running game locks mod `.pak` files,
//! which otherwise surfaces as confusing partial failures.
//!
//! No new dependency and no unsafe: Linux scans `/proc`, Windows
//! asks `tasklist`, macOS asks `ps`. Any error (missing tool,
//! unreadable `/proc`, …) means "not running" — this only drives a
//! warning, so a false negative is the old behaviour and a false
//! positive would block work for no reason. Called on click, never
//! per frame (the Windows/macOS paths spawn a process).

/// Process names the game runs under, without extension. The KCD2
/// executable is `KingdomCome.exe` (same name as KCD1); the other
/// spellings cover renamed/Proton-wrapped installs.
// Not the install-dir name (`KingdomComeDeliverance2`): that can
// appear as a path argument to unrelated processes.
const GAME_PROCESS_NAMES: &[&str] = &["kingdomcome", "kingdomcome2"];

/// Whether a process name or command-line token names the game.
/// Accepts full paths (`…/Bin/Win64…/KingdomCome.exe`, Proton
/// command lines) and bare names, case-insensitively.
#[must_use]
pub fn is_kcd2_process_name(name: &str) -> bool {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim()
        .trim_matches(['"', '\'']);
    // A glued-args token (`"KingdomCome.exe" -devmode` as one
    // cmdline entry): cut at the first `.exe` that is followed by
    // a space or quote. Mixed-case extensions (`.Exe`) count.
    let lower = base.to_ascii_lowercase();
    let base = match lower.find(".exe") {
        Some(i) if base[i + 4..].starts_with([' ', '"', '\'']) || i + 4 == base.len() => &base[..i],
        _ => base,
    };
    GAME_PROCESS_NAMES
        .iter()
        .any(|known| base.eq_ignore_ascii_case(known))
}

/// Pure parser for `tasklist /FO CSV /NH` output (Windows): the
/// first CSV field of each line is the image name. Locale does
/// not matter — `/NH` drops the localized header and the later
/// localized columns are never read. Kept cfg-free so the parsing
/// is fixture-tested on every platform, not only on Windows.
#[must_use]
pub fn parse_tasklist_csv(output: &str) -> bool {
    output
        .lines()
        .filter_map(|line| line.split(',').next())
        .any(is_kcd2_process_name)
}

/// Pure parser for `ps -axo comm=` output (macOS): one command
/// path/name per line.
#[must_use]
pub fn parse_ps_comm(output: &str) -> bool {
    output.lines().any(is_kcd2_process_name)
}

/// Pure check of a Linux `/proc/<pid>/cmdline` blob: NUL-separated
/// argv tokens, any of which may be the Proton/Wine game path.
#[must_use]
pub fn cmdline_has_game(cmdline: &[u8]) -> bool {
    cmdline
        .split(|b| *b == 0)
        .filter_map(|token| std::str::from_utf8(token).ok())
        .any(is_kcd2_process_name)
}

/// Whether a KCD2 process appears to be running right now.
/// Best-effort: `false` on any error.
#[must_use]
pub fn is_kcd2_running() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux_proc_scan()
    }
    #[cfg(target_os = "windows")]
    {
        windows_tasklist()
    }
    #[cfg(target_os = "macos")]
    {
        macos_ps()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        false
    }
}

#[cfg(target_os = "linux")]
fn linux_proc_scan() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    entries.filter_map(Result::ok).any(|entry| {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return false;
        };
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        // comm is truncated to 15 chars ("KingdomCome.exe" just
        // fits); cmdline carries the full Proton/Wine path. Check
        // both, token by token for cmdline.
        if let Ok(comm) = std::fs::read_to_string(entry.path().join("comm"))
            && is_kcd2_process_name(comm.trim())
        {
            return true;
        }
        std::fs::read(entry.path().join("cmdline")).is_ok_and(|cmdline| cmdline_has_game(&cmdline))
    })
}

#[cfg(target_os = "windows")]
fn windows_tasklist() -> bool {
    use std::os::windows::process::CommandExt as _;
    // CREATE_NO_WINDOW: ModForge is a GUI app; a bare Command would
    // flash a console window on every export/install click.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = std::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    output.is_ok_and(|out| parse_tasklist_csv(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(target_os = "macos")]
fn macos_ps() -> bool {
    let output = std::process::Command::new("ps")
        .args(["-axo", "comm="])
        .output();
    output.is_ok_and(|out| parse_ps_comm(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(test)]
mod tests;
