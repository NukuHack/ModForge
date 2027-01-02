//! Window shell helpers: theme, fonts, opening files/URLs in
//! the OS default handler.

use super::{ACCENT, ACTIVE_BG, BG, HOVER_BG, INACTIVE_BG, SURFACE, TEXT, TITLEBAR};
use std::path::{Path, PathBuf};

pub fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = TITLEBAR;
    visuals.faint_bg_color = SURFACE;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke.color = TITLEBAR;
    visuals.widgets.noninteractive.bg_fill = SURFACE;
    visuals.widgets.inactive.bg_fill = INACTIVE_BG;
    visuals.widgets.hovered.bg_fill = HOVER_BG;
    // egui styles a keyboard-focused widget with the
    // *active* visuals, so this fill + stroke are the
    // focus indicator: a 2px ACCENT ring on a fill TEXT
    // stays readable on (plain ACCENT put it at 1.5:1).
    visuals.widgets.active.bg_fill = ACTIVE_BG;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(2.0, ACCENT);
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, ACCENT);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
    ] {
        widget.fg_stroke.color = TEXT;
    }
    ctx.set_visuals(visuals);
    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    ctx.set_global_style(style);
}

/// Add a system CJK font as fallback so Chinese/Japanese/Korean UI text and
/// mod data render on every OS (egui's bundled fonts have no CJK).
/// System fonts that cover CJK beyond the embedded subset (which only
/// has the UI translations' characters — game localization text needs
/// thousands more hanzi/hangul/kana). Discovery, in order:
/// fontconfig charset queries (Linux), known install paths per OS,
/// then a scan of the usual font directories. Returns font file bytes.
pub(super) fn system_cjk_fonts() -> Vec<Vec<u8>> {
    let mut paths: Vec<PathBuf> = Vec::new();
    // fontconfig: ask for a font covering a hanzi, a traditional-only
    // hanzi, hangul and kana; distinct answers cover each script.
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    for charset in ["6ce2", "97d3", "ac00", "3042"] {
        if let Ok(out) = std::process::Command::new("fc-match")
            .args(["-f", "%{file}", &format!(":charset={charset}")])
            .output()
        {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !path.is_empty() {
                paths.push(path.into());
            }
        }
    }
    let candidates: &[&str] = &[
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\msjh.ttc",
        "C:\\Windows\\Fonts\\malgun.ttf",
        "C:\\Windows\\Fonts\\YuGothM.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/AppleSDGothicNeo.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        // Debian/Ubuntu, Fedora (google-noto-cjk), Arch, openSUSE, …
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-VF.ttf",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/usr/share/fonts/wqy-zenhei/wqy-zenhei.ttc",
        "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    ];
    paths.extend(candidates.iter().map(PathBuf::from));
    // Last resort: scan font dirs for anything CJK-flavoured.
    fn scan(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if depth == 0 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                scan(&path, depth - 1, out);
            } else {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if [
                    "cjk",
                    "notosanssc",
                    "notosanstc",
                    "notosansjp",
                    "notosanskr",
                    "wqy",
                    "nanum",
                    "droidsansfallback",
                ]
                .iter()
                .any(|k| name.contains(k))
                    && !name.contains("bold")
                    && !name.contains("serif")
                {
                    out.push(path);
                }
            }
        }
    }
    let mut scanned = Vec::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    for dir in [
        Some(PathBuf::from("/usr/share/fonts")),
        home.as_ref().map(|h| h.join(".local/share/fonts")),
        home.as_ref().map(|h| h.join(".fonts")),
    ]
    .into_iter()
    .flatten()
    {
        scan(&dir, 3, &mut scanned);
    }
    scanned.sort();
    paths.extend(scanned);

    let mut seen = std::collections::HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.clone()))
        .filter_map(|path| std::fs::read(path).ok())
        // sanity: a real font file, not an error page or empty stub
        .filter(|bytes| bytes.len() > 100_000)
        .take(4)
        .collect()
}

pub fn install_fonts(ctx: &egui::Context, system: Vec<Vec<u8>>) {
    ctx.set_fonts(font_definitions(system));
}

/// The font stack: egui's bundled fonts, then the embedded
/// symbol/CJK subsets and any system CJK fonts as fallback
/// (split out so tests can pin the fallback order).
#[must_use]
pub fn font_definitions(system: Vec<Vec<u8>>) -> egui::FontDefinitions {
    // Embedded fallback subsets (assets/fonts/, scripts/subset-fonts.py):
    // egui's bundled font has no CJK/Cyrillic-ext/arrows, which rendered
    // as boxes on systems without a CJK font installed.
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [
        (
            "symbols",
            &include_bytes!("../../../../assets/fonts/ModForgeSymbols.ttf")[..],
        ),
        (
            "cjk-subset",
            &include_bytes!("../../../../assets/fonts/ModForgeCJK.otf")[..],
        ),
    ] {
        fonts.font_data.insert(
            name.to_owned(),
            std::sync::Arc::new(egui::FontData::from_static(bytes)),
        );
    }
    // System CJK fonts cover game/user text beyond the subset; they go
    // before the subset in the fallback list so full coverage wins.
    // Loaded off-thread at startup (see App::new); empty on the
    // first call.
    let system_count = system.len();
    for (i, bytes) in system.into_iter().enumerate() {
        fonts.font_data.insert(
            format!("cjk-system-{i}"),
            std::sync::Arc::new(egui::FontData::from_owned(bytes)),
        );
    }
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let list = fonts.families.entry(family).or_default();
        list.push("symbols".to_owned());
        list.extend((0..system_count).map(|i| format!("cjk-system-{i}")));
        list.push("cjk-subset".to_owned());
    }
    fonts
}

fn spawn(program: &str, args: &[&str]) {
    let _ = std::process::Command::new(program).args(args).spawn();
}

pub fn open_in_file_manager(path: &Path) {
    #[cfg(target_os = "windows")]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let program = "xdg-open";
    spawn(program, &[&path.to_string_lossy()]);
}

pub fn open_in_browser(url: &str) {
    #[cfg(target_os = "windows")]
    spawn("rundll32", &["url.dll,FileProtocolHandler", url]);
    #[cfg(target_os = "macos")]
    spawn("open", &[url]);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    spawn("xdg-open", &[url]);
}

/// Where Steam/Proton launch output goes: beside
/// `modforge.log` in the config dir, not ModForge's stdout.
#[must_use]
pub fn kcd_launch_log_path(config_dir: &Path) -> PathBuf {
    config_dir.join("kcd-launch.log")
}

/// Outcome of a launch click, for the toast.
#[derive(Debug)]
pub struct GameLaunch {
    pub log_path: PathBuf,
    /// Whether Steam/Proton output actually lands in
    /// `log_path`. False when Steam was already running on
    /// Linux: the game then inherits that Steam's original
    /// stdout/stderr, which nothing ModForge spawns can
    /// redirect after the fact (see `launch_game_steam`).
    pub output_to_log: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaunchStrategy {
    /// Linux, Steam not running: start Steam ourselves with
    /// stdout/stderr on the log, wait until it is ready,
    /// then ask it to run the game. The whole tree (Steam,
    /// Proton, Fossilize, ld.so, the game) inherits the log.
    ColdStartSteam,
    /// Linux, Steam already running: hand the URL to the OS
    /// handler; game output goes wherever that Steam's
    /// output already goes, not to the log.
    SteamAlreadyRunning,
    /// Windows/macOS (unchanged), and the Linux fallback
    /// when no `steam` binary is on PATH (e.g. a
    /// Flatpak-only install): OS handler, its own output on
    /// the log.
    OsHandler,
}

#[must_use]
const fn launch_strategy(linux: bool, steam_running: bool) -> LaunchStrategy {
    match (linux, steam_running) {
        (true, false) => LaunchStrategy::ColdStartSteam,
        (true, true) => LaunchStrategy::SteamAlreadyRunning,
        (false, _) => LaunchStrategy::OsHandler,
    }
}

/// The Steam client's `comm` is exactly `steam`; helpers
/// (`steamwebhelper`, `steam-runtime…`) are not the client
/// a rungameid request forwards to.
#[cfg(any(target_os = "linux", test))]
#[must_use]
fn is_steam_client_comm(comm: &str) -> bool {
    comm.trim() == "steam"
}

/// `steamwebhelper` (14 chars, fits `comm`) only runs once
/// the client UI is up — a readiness signal for cold start.
#[cfg(any(target_os = "linux", test))]
#[must_use]
fn is_steam_webhelper_comm(comm: &str) -> bool {
    comm.trim() == "steamwebhelper"
}

/// Whether one of *our* processes has a matching `comm`.
/// Best-effort: any `/proc` error means "not running" — a
/// false negative cold-starts a second `steam`, which just
/// forwards to the running client (today's behaviour), and
/// a false positive takes the handler path (also today's).
#[cfg(target_os = "linux")]
#[must_use]
fn linux_process_running(comm_matches: fn(&str) -> bool) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let Ok(our_uid) = std::fs::metadata("/proc/self").map(|m| m.uid()) else {
        return false;
    };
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
        // Another user's Steam is not ours to forward to.
        if entry.metadata().map_or(true, |m| m.uid() != our_uid) {
            return false;
        }
        if !std::fs::read_to_string(entry.path().join("comm")).is_ok_and(|comm| comm_matches(&comm))
        {
            return false;
        }
        // A zombie keeps its `comm` but has an empty cmdline.
        std::fs::read(entry.path().join("cmdline")).is_ok_and(|cmdline| !cmdline.is_empty())
    })
}

/// Where the client listens for forwarded commands. A pipe
/// appearing (or being recreated) after we spawn Steam is
/// the other readiness signal; a stale pipe left by a
/// crashed Steam must not count, hence the before/after
/// snapshot comparison in the poll loop.
#[cfg(any(target_os = "linux", test))]
#[must_use]
fn steam_pipe_candidates(home: &Path) -> Vec<PathBuf> {
    [
        ".steam/steam.pipe",
        ".local/share/Steam/steam.pipe",
        ".var/app/com.valvesoftware.Steam/.steam/steam.pipe",
    ]
    .iter()
    .map(|rel| home.join(rel))
    .collect()
}

#[cfg(target_os = "linux")]
type PipeSnapshot = Vec<Option<(u64, std::time::SystemTime)>>;

#[cfg(target_os = "linux")]
fn pipe_snapshot(candidates: &[PathBuf]) -> PipeSnapshot {
    use std::os::unix::fs::MetadataExt as _;
    candidates
        .iter()
        .map(|path| {
            std::fs::metadata(path).ok().map(|m| {
                (
                    m.ino(),
                    m.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH),
                )
            })
        })
        .collect()
}

#[cfg(any(target_os = "linux", test))]
#[must_use]
fn any_changed<T: PartialEq>(before: &[T], after: &[T]) -> bool {
    before.len() != after.len() || before.iter().zip(after).any(|(b, a)| b != a)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(any(target_os = "linux", test))]
enum PollAction {
    Wait,
    SendRungame,
    /// Steam went away before it was ready (user quit at
    /// the login window, bootstrap failed): sending
    /// rungameid now would cold-start Steam again against
    /// the user's action, so don't.
    Abort,
}

/// One observation of the cold-start poll loop.
#[derive(Debug, Clone, Copy, Default)]
#[cfg(any(target_os = "linux", test))]
struct PollState {
    /// Steam looks ready to take a rungameid (webhelper
    /// up, or a fresh `steam.pipe` appeared).
    ready: bool,
    /// The `steam` process ModForge spawned has exited.
    child_exited: bool,
    /// A Steam client is running (only checked once the
    /// spawned child has exited).
    steam_running: bool,
    /// The readiness wait has run its full course.
    timed_out: bool,
}

#[cfg(any(target_os = "linux", test))]
#[must_use]
const fn poll_action(state: PollState) -> PollAction {
    if state.child_exited && !state.steam_running {
        // Our Steam is gone and no client replaced it
        // (bootstrap restart leaves a client behind).
        PollAction::Abort
    } else if state.ready || state.child_exited || state.timed_out {
        // Ready, or the bootstrap handed over to a running
        // client, or we waited long enough: a forwarded
        // rungameid is queued/handled by Steam itself from
        // here, so sending beats waiting forever.
        PollAction::SendRungame
    } else {
        PollAction::Wait
    }
}

fn launch_program(url: &str) -> (&'static str, Vec<String>) {
    #[cfg(target_os = "windows")]
    {
        (
            "rundll32",
            vec!["url.dll,FileProtocolHandler".to_owned(), url.to_owned()],
        )
    }
    #[cfg(target_os = "macos")]
    {
        ("open", vec![url.to_owned()])
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        ("xdg-open", vec![url.to_owned()])
    }
}

/// Open the launch log for appending, with a timestamped
/// header per launch. Past the usual log cap it starts
/// fresh instead of growing forever. `None` on any failure:
/// launching must never block on logging.
fn open_launch_log(path: &Path) -> Option<std::fs::File> {
    use std::io::Write as _;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let oversized =
        std::fs::metadata(path).is_ok_and(|m| m.len() > modforge_core::log::MAX_LOG_BYTES);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(!oversized)
        .write(oversized)
        .truncate(oversized)
        .open(path)
        .ok()?;
    let _ = writeln!(
        file,
        "--- KCD2 launch via Steam {} ---",
        modforge_core::util::datetime_string()
    );
    Some(file)
}

fn note_launch_log(log: Option<&std::fs::File>, note: &str) {
    use std::io::Write as _;
    if let Some(file) = log {
        let _ = writeln!(&*file, "{note}");
    }
}

/// Spawn detached with stdin closed and stdout/stderr on
/// the launch log (null when there is no log — never
/// ModForge's terminal).
fn spawn_detached(
    program: &str,
    args: &[String],
    log: Option<&std::fs::File>,
) -> std::io::Result<std::process::Child> {
    let mut command = std::process::Command::new(program);
    command.args(args).stdin(std::process::Stdio::null());
    match log {
        Some(file) => {
            // stdout and stderr share the file (clones of
            // one append-mode handle); a failed clone falls
            // back to null, never the terminal.
            let stdout = file
                .try_clone()
                .map_or_else(|_| std::process::Stdio::null(), std::process::Stdio::from);
            let stderr = file
                .try_clone()
                .map_or_else(|_| std::process::Stdio::null(), std::process::Stdio::from);
            command.stdout(stdout).stderr(stderr);
        }
        None => {
            command
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
        }
    }
    // Own process group on Linux: Ctrl-C in, or closing,
    // the terminal ModForge was started from must not
    // SIGINT/SIGHUP Steam and the game with it.
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    };
    command.spawn()
}

/// Cold-start poll (background thread, so the UI never
/// blocks on Steam's startup/update/login): wait until the
/// Steam we spawned is ready to take a rungameid, then
/// deliver it. Delivering only after readiness also keeps
/// the request alive across Steam's self-update restart,
/// which a rungameid passed on the cold-start command line
/// might not survive.
#[cfg(target_os = "linux")]
#[allow(
    clippy::needless_pass_by_value,
    reason = "owned: moved into the poll thread, outlives the click"
)]
fn deliver_rungame_when_ready(
    mut steam: std::process::Child,
    url: String,
    log: Option<std::fs::File>,
    pipes: Vec<PathBuf>,
    pipes_before: PipeSnapshot,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let child_exited = !matches!(steam.try_wait(), Ok(None));
        let ready = linux_process_running(is_steam_webhelper_comm)
            || any_changed(&pipes_before, &pipe_snapshot(&pipes));
        let steam_running = child_exited && linux_process_running(is_steam_client_comm);
        match poll_action(PollState {
            ready,
            child_exited,
            steam_running,
            timed_out: std::time::Instant::now() >= deadline,
        }) {
            PollAction::Wait => {}
            PollAction::Abort => {
                note_launch_log(
                    log.as_ref(),
                    "Steam exited before it was ready; not asking it to run KCD2.",
                );
                return;
            }
            PollAction::SendRungame => {
                // The same binary that just started Steam
                // forwards the URL to it; the OS handler is
                // the fallback if that spawn fails.
                if spawn_detached("steam", std::slice::from_ref(&url), log.as_ref()).is_err() {
                    let _ = spawn_detached("xdg-open", std::slice::from_ref(&url), log.as_ref());
                }
                return;
            }
        }
    }
}

/// Launch KCD2 through Steam, keeping Steam/Proton output
/// out of ModForge's terminal where that is possible.
///
/// Linux, Steam not running: ModForge starts Steam itself,
/// detached, with stdout/stderr on `kcd-launch.log`, waits
/// (in a background thread) until it is ready, then asks
/// it to run the game — the whole tree inherits the log.
///
/// Linux, Steam already running: capture is impossible
/// without the user's own Steam launch options.
/// `steam -applaunch …`, a forwarded rungameid and env vars
/// on either only send a request to the running client;
/// the game is spawned by that client and inherits *its*
/// stdout/stderr. The one supported redirect is a launch
/// option (`%command% > … 2>&1`) in the user's
/// `localconfig.vdf`, which ModForge must never edit
/// silently, and rewriting a running process's descriptors
/// would need ptrace injection. So the warm case is left
/// exactly as Steam was started, and the toast and the log
/// header say output is not captured instead of promising
/// the log.
///
/// Windows/macOS keep the previous behaviour: OS handler
/// with its own output on the log.
#[must_use]
pub fn launch_game_steam(config_dir: &Path) -> GameLaunch {
    let log_path = kcd_launch_log_path(config_dir);
    let url = format!("steam://rungameid/{}", modforge_core::steam::KCD2_APP_ID);
    #[cfg(target_os = "linux")]
    let steam_running = linux_process_running(is_steam_client_comm);
    #[cfg(not(target_os = "linux"))]
    let steam_running = false;
    let strategy = launch_strategy(cfg!(target_os = "linux"), steam_running);

    #[cfg(target_os = "linux")]
    if strategy == LaunchStrategy::ColdStartSteam {
        let log = open_launch_log(&log_path);
        let pipes = std::env::var_os("HOME")
            .map(|home| steam_pipe_candidates(Path::new(&home)))
            .unwrap_or_default();
        let pipes_before = pipe_snapshot(&pipes);
        if let Ok(steam) = spawn_detached("steam", &[], log.as_ref()) {
            note_launch_log(
                log.as_ref(),
                "ModForge started Steam; Steam, Proton and game output go to this log.",
            );
            let thread_log = log.as_ref().and_then(|file| file.try_clone().ok());
            drop(std::thread::spawn(move || {
                deliver_rungame_when_ready(steam, url, thread_log, pipes, pipes_before);
            }));
            return GameLaunch {
                log_path,
                output_to_log: true,
            };
        }
        // No `steam` on PATH (Flatpak-only install, …): fall
        // through to the OS handler, which knows where
        // Steam lives; a Steam it starts inherits the log.
        note_launch_log(
            log.as_ref(),
            "No steam binary on PATH; handing the launch to the OS handler.",
        );
        let (program, args) = launch_program(&url);
        let _ = spawn_detached(program, &args, log.as_ref());
        return GameLaunch {
            log_path,
            output_to_log: true,
        };
    }

    let log = open_launch_log(&log_path);
    if strategy == LaunchStrategy::SteamAlreadyRunning {
        note_launch_log(
            log.as_ref(),
            "Steam was already running; game output goes to Steam's original \
             stdout/stderr, not this log.",
        );
    }
    let (program, args) = launch_program(&url);
    let _ = spawn_detached(program, &args, log.as_ref());
    GameLaunch {
        log_path,
        output_to_log: strategy != LaunchStrategy::SteamAlreadyRunning,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_log_lives_beside_modforge_log() {
        assert_eq!(
            kcd_launch_log_path(Path::new("/cfg")),
            PathBuf::from("/cfg/kcd-launch.log")
        );
    }

    #[test]
    fn launch_program_opens_steam_url() {
        let (program, args) = launch_program("steam://rungameid/1771300");
        assert!(!program.is_empty());
        assert!(args.iter().any(|a| a == "steam://rungameid/1771300"));
    }

    #[test]
    fn launch_log_appends_headers_and_caps() {
        let dir = std::env::temp_dir().join(format!("modforge-launch-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("kcd-launch.log");
        drop(open_launch_log(&path).expect("open log"));
        drop(open_launch_log(&path).expect("reopen log"));
        let text = std::fs::read_to_string(&path).expect("read log");
        assert_eq!(text.matches("KCD2 launch via Steam").count(), 2);
        // Oversized: next launch starts fresh, one header.
        std::fs::write(
            &path,
            vec![b'x'; usize::try_from(modforge_core::log::MAX_LOG_BYTES).expect("cap fits") + 1],
        )
        .expect("bloat log");
        drop(open_launch_log(&path).expect("reopen oversized log"));
        let text = std::fs::read_to_string(&path).expect("read capped log");
        assert_eq!(text.matches("KCD2 launch via Steam").count(), 1);
        assert!(text.len() < 200);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn launch_strategy_matrix() {
        // Linux cold start is the only fully captured path;
        // Linux warm cannot be captured; other OSes keep
        // the handler behaviour whatever Steam is doing.
        assert_eq!(launch_strategy(true, false), LaunchStrategy::ColdStartSteam);
        assert_eq!(
            launch_strategy(true, true),
            LaunchStrategy::SteamAlreadyRunning
        );
        assert_eq!(launch_strategy(false, false), LaunchStrategy::OsHandler);
        assert_eq!(launch_strategy(false, true), LaunchStrategy::OsHandler);
    }

    #[test]
    fn steam_comm_matchers_are_exact() {
        assert!(is_steam_client_comm("steam"));
        assert!(is_steam_client_comm("steam\n"));
        assert!(!is_steam_client_comm("steamwebhelper"));
        assert!(!is_steam_client_comm("steam-runtime"));
        assert!(!is_steam_client_comm("ModForge"));
        assert!(is_steam_webhelper_comm("steamwebhelper\n"));
        assert!(!is_steam_webhelper_comm("steam"));
    }

    #[test]
    fn poll_action_matrix() {
        use PollAction::{Abort, SendRungame, Wait};
        let state = |ready, child_exited, steam_running, timed_out| PollState {
            ready,
            child_exited,
            steam_running,
            timed_out,
        };
        // Still starting: wait.
        assert_eq!(poll_action(state(false, false, false, false)), Wait);
        // Ready (webhelper up / fresh pipe): send, whether
        // or not the bootstrap child is still around.
        assert_eq!(poll_action(state(true, false, false, false)), SendRungame);
        assert_eq!(poll_action(state(true, true, true, false)), SendRungame);
        // Bootstrap handed over to a running client: send.
        assert_eq!(poll_action(state(false, true, true, false)), SendRungame);
        // Steam quit before ready: never resurrect it, even
        // if a readiness signal fired on the way out.
        assert_eq!(poll_action(state(false, true, false, false)), Abort);
        assert_eq!(poll_action(state(true, true, false, false)), Abort);
        assert_eq!(poll_action(state(false, true, false, true)), Abort);
        // Waited long enough with Steam still alive: send
        // anyway, Steam queues/handles the request itself.
        assert_eq!(poll_action(state(false, false, false, true)), SendRungame);
    }

    #[test]
    fn pipe_snapshot_change_detection() {
        let none: Vec<Option<u64>> = vec![None, None];
        assert!(!any_changed(&none, &none.clone()));
        // A pipe appearing counts; a stale pipe that was
        // already there unchanged does not.
        assert!(any_changed(&none, &[Some(7), None]));
        assert!(!any_changed(&[Some(7), None], &[Some(7), None]));
        assert!(any_changed(&[Some(7), None], &[Some(8), None]));
        assert!(any_changed(&none, &[None]));
    }

    #[test]
    fn steam_pipe_candidates_live_under_home() {
        let pipes = steam_pipe_candidates(Path::new("/home/u"));
        assert_eq!(pipes.len(), 3);
        assert!(pipes.iter().all(|p| p.starts_with("/home/u")));
        assert!(pipes.iter().all(|p| p.ends_with("steam.pipe")));
    }
}

/// WCAG 2.x contrast ratio between two opaque colours.
/// Test-only: it exists to pin the palette (below).
#[cfg(test)]
#[must_use]
pub fn contrast_ratio(a: egui::Color32, b: egui::Color32) -> f32 {
    fn luminance(c: egui::Color32) -> f32 {
        let channel = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    }
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod contrast_tests {
    use super::super::{DANGER, MUTED, SUCCESS, WARNING};
    use super::*;

    /// The one theme is dark (no light theme exists to
    /// measure): every text colour on every panel/widget
    /// fill it is drawn on must clear WCAG AA 4.5:1 for
    /// normal text. Hover is transient and carries TEXT
    /// (6.3:1); ACCENT/DANGER on the hover fill measure
    /// 4.3/3.9 and are not text-on-hover pairs in the UI
    /// (button text is TEXT), so they are not pinned here.
    #[test]
    fn palette_text_pairs_clear_wcag_aa() {
        let fills = [
            ("BG", BG),
            ("SURFACE", SURFACE),
            ("TITLEBAR", TITLEBAR),
            ("INACTIVE_BG", INACTIVE_BG),
            ("ACTIVE_BG", ACTIVE_BG),
        ];
        for (fg_name, fg) in [
            ("TEXT", TEXT),
            ("MUTED", MUTED),
            ("ACCENT", ACCENT),
            ("DANGER", DANGER),
            ("SUCCESS", SUCCESS),
            ("WARNING", WARNING),
        ] {
            for (bg_name, bg) in fills {
                let ratio = contrast_ratio(fg, bg);
                assert!(ratio >= 4.5, "{fg_name} on {bg_name}: {ratio:.2}:1 < 4.5:1");
            }
        }
        // Selected-row text (TITLEBAR on ACCENT selection)
        // and button text on the hover fill.
        assert!(contrast_ratio(TITLEBAR, ACCENT) >= 4.5);
        assert!(contrast_ratio(TEXT, HOVER_BG) >= 4.5);
        // The focus ring itself against the panel behind it
        // (non-text floor is 3:1; ACCENT clears 4.5 anyway).
        assert!(contrast_ratio(ACCENT, BG) >= 4.5);
    }

    #[test]
    fn embedded_font_fallbacks_are_registered() {
        let fonts = font_definitions(Vec::new());
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            let list = &fonts.families[&family];
            let symbols = list.iter().position(|n| n == "symbols").unwrap();
            let cjk = list.iter().position(|n| n == "cjk-subset").unwrap();
            assert!(symbols > 0 && cjk > symbols, "{family:?}: {list:?}");
        }
        assert!(AsRef::<[u8]>::as_ref(&*fonts.font_data["symbols"].font).len() > 10_000);
        assert!(AsRef::<[u8]>::as_ref(&*fonts.font_data["cjk-subset"].font).len() > 10_000);
    }
}
