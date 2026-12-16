//! Window shell helpers: theme, fonts, opening files/URLs in
//! the OS default handler.

use super::{ACCENT, BG, SURFACE, TEXT, TITLEBAR};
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
    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(0x31, 0x32, 0x44);
    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(0x45, 0x47, 0x5a);
    visuals.widgets.active.bg_fill = ACCENT;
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
    ctx.set_fonts(fonts);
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
