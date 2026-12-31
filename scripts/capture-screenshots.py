#!/usr/bin/env python3
"""Capture README screenshots on a real desktop session.

Headless rendering was tried in the sandbox (2026-12-31) and is
not honestly feasible there: Xvfb lacks libxkbcommon-x11 (the
GUI panics at startup) and no Wayland compositor is installed,
so this script drives the real binary on your desktop instead.

It builds a synthetic game folder + config in a temp dir (demo
mods, one table pak — no real game data in the shots), launches
ModForge against it, and walks a page list: navigate to the
named page, maximize the window, press Enter, and the screen is
captured to docs/screenshots/<page>.png. Your real config and
game folder are never touched (XDG_CONFIG_HOME / APPDATA point
at the temp dir for the child process only).

Capture backends: ffmpeg x11grab (Linux X11), grim (Linux
Wayland), screencapture (macOS). Windows: not automated — use
Win+Shift+S and save over the same file names.

Usage:
  python3 scripts/capture-screenshots.py [path-to-ModForge]
  python3 scripts/capture-screenshots.py --pages home,mods
"""
import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "docs" / "screenshots"
PAGES = ["home", "mods", "browser", "merge", "loadout", "settings"]

MANIFEST = """<kcd_mod><info><modid>{modid}</modid><name>{name}</name>
<description>Synthetic demo mod for screenshots</description>
<author>demo</author><version>1.0</version>
<created_on>2026-01-01</created_on>
<modifies_level>false</modifies_level></info></kcd_mod>
"""


def table_pak(path):
    rows = "".join(
        f'<perk perk_id="demo_perk_{i}" ui_name="ui_demo_{i}"/>'
        for i in range(50)
    )
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr(
            "Libs/Tables/rpg/perk.xml",
            f"<database><perks>{rows}</perks></database>",
        )
        z.writestr("Scripts/Mods/demo.lua", "-- demo\n")


def synthetic_game(root):
    game = root / "game"
    (game / "Data").mkdir(parents=True)
    (game / "Localization").mkdir()
    table_pak(game / "Data" / "Tables.pak")
    for modid in ["alpha_mod", "beta_mod", "gamma_mod"]:
        mod = game / "Mods" / modid
        (mod / "Data").mkdir(parents=True)
        (mod / "mod.manifest").write_text(
            MANIFEST.format(modid=modid, name=modid.replace("_", " ").title())
        )
        table_pak(mod / "Data" / "data.pak")
    config = root / "config"
    (config / "modforge").mkdir(parents=True)
    (config / "modforge" / "userconfig.json").write_text(
        json.dumps({"gameDir": str(game), "language": "en", "version": 1})
    )
    return game, config


def capture(dest):
    if sys.platform == "darwin":
        cmd = ["screencapture", "-x", str(dest)]
    elif os.environ.get("WAYLAND_DISPLAY") and shutil.which("grim"):
        cmd = ["grim", str(dest)]
    elif os.environ.get("DISPLAY") and shutil.which("ffmpeg"):
        # Full-screen grab; the window is maximized by hand.
        cmd = [
            "ffmpeg", "-y", "-f", "x11grab",
            "-video_size", os.environ.get("SCREEN_SIZE", "1920x1080"),
            "-i", os.environ["DISPLAY"],
            "-frames:v", "1", str(dest),
        ]
    else:
        sys.exit(
            "no capture backend: need ffmpeg (X11), grim (Wayland), "
            "or screencapture (macOS); on Windows use Win+Shift+S"
        )
    subprocess.run(cmd, check=True, capture_output=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", default="ModForge")
    parser.add_argument("--pages", default=",".join(PAGES))
    args = parser.parse_args()
    pages = [p.strip() for p in args.pages.split(",") if p.strip()]

    with tempfile.TemporaryDirectory(prefix="modforge-shots-") as tmp:
        game, config = synthetic_game(pathlib.Path(tmp))
        env = dict(os.environ)
        env["XDG_CONFIG_HOME"] = str(config)
        env["APPDATA"] = str(config)
        print(f"synthetic game: {game}")
        app = subprocess.Popen([args.binary], env=env)
        try:
            time.sleep(3)
            OUT.mkdir(parents=True, exist_ok=True)
            for page in pages:
                input(
                    f"Navigate to the {page!r} page, maximize, "
                    "then press Enter to capture (Ctrl+C to stop)… "
                )
                dest = OUT / f"{page}.png"
                capture(dest)
                print(f"wrote {dest.relative_to(ROOT)} "
                      f"({dest.stat().st_size} bytes)")
        finally:
            app.terminate()
            try:
                app.wait(timeout=5)
            except subprocess.TimeoutExpired:
                app.kill()
    print("\nAdd to README.md under the intro, e.g.:")
    for page in pages:
        print(f"![{page}](docs/screenshots/{page}.png)")


if __name__ == "__main__":
    main()
