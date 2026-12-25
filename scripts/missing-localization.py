#!/usr/bin/env python3
"""List localization keys a KCD2 mod references but does not ship.

A key is "referenced" when a table XML attribute would be a
click-to-open-in-Localization relation in ModForge. This mirrors
`classify_attr_link` in crates/modforge/src/pages/items.rs
(localization branch only, same precedence):

  * UiSound and IconId/icon/.dds values are never localization
  * UIName / UIDesc / UIInfo attributes
  * ui_* values on attributes whose name contains "ui"
  * *_ui_name / *_ui_desc / *_ui_lore_desc / *_ui_info style
    attributes (any *_ui_* attribute ending _name/_desc/_info;
    perk_ui_name = perk_onslaught_name carries no ui_ prefix)
  * any other ui_* value (classifier fallback)

The mod's own keys come from Localization/*_xml.pak text*.xml
rows (first cell), all languages unioned, folder/pak names
case-insensitive (english_xml.pak, Vietnamese_xml.pak, ...),
plus loose Localization XML. Referenced keys the mod itself
does not define are listed, sorted, with a referencing example.

With --vanilla <KCD2 dir>, keys already present in the vanilla
localization paks are excluded too, leaving only keys that
would show as raw key text in game. Without it, vanilla keys
are listed as missing-from-mod (they still work in game).

  python3 scripts/missing-localization.py ~/Games/KCD2/Mods/all_perks
  python3 scripts/missing-localization.py mods.zip --vanilla ~/Games/KCD2
  python3 scripts/missing-localization.py ~/Games/KCD2/Mods --json
  python3 scripts/missing-localization.py all_perks --lua --strict

Input is a mod folder, a Mods folder (every subfolder with a
mod.manifest), or a zip of either. --lua also scans quoted
ui_* strings in Lua files (off by default: noisier).
Exit code 0 normally; --strict exits 1 when any key is still
missing after vanilla exclusion.
"""
import argparse
import signal
signal.signal(signal.SIGPIPE, signal.SIG_DFL)
import collections
import json
import os
import re
import sys
import tempfile
import zipfile
import xml.etree.ElementTree as ET

LUA_KEY = re.compile(r"""["'](ui_[A-Za-z0-9_]+)["']""")


def is_localization_ref(name, value):
    """Mirror classify_attr_link's localization branch."""
    v = value.strip()
    if not v or v.isdigit() or any(c.isspace() for c in v):
        return False  # buff_ui_name="0" is a sentinel, not a key
    low_name, low_v = name.lower(), v.lower()
    if low_name == "uisound":
        return False
    if name in ("IconId", "icon_id", "Icon", "icon") or low_v.endswith(".dds"):
        return False
    if name in ("UIName", "UIDesc", "UIInfo"):
        return True
    if v.startswith("ui_") and "ui" in low_name:
        return True
    if "_ui_" in low_name and low_name.endswith(("_name", "_desc", "_info")):
        return True
    return v.startswith("ui_")


def table_keys(data):
    """Localization keys from a text*.xml table (first cell)."""
    keys = set()
    try:
        root = ET.fromstring(data)
    except ET.ParseError:
        # Real localization XML is often not well-formed
        # (raw &, UTF-8 under a us-ascii declaration): fall
        # back to first-cell scanning.
        text = data.decode("utf-8", "replace")
        return {k.strip() for k in re.findall(
            r"<Row>\s*<Cell>([^<]+)</Cell>", text, re.IGNORECASE)
            if k.strip()}
    for row in root.iter():
        if row.tag.rsplit("}", 1)[-1].lower() != "row":
            continue
        cells = [c for c in row if c.tag.rsplit("}", 1)[-1].lower() == "cell"]
        if cells and cells[0].text and cells[0].text.strip():
            keys.add(cells[0].text.strip())
    return keys


def referenced_keys(data):
    """(key, attribute) pairs referenced by one table XML."""
    refs = []
    try:
        root = ET.fromstring(data)
    except ET.ParseError:
        text = data.decode("utf-8", "replace")
        return [(v.strip(), n) for n, v in re.findall(
            r'([A-Za-z_][\w]*)\s*=\s*"([^"]*)"', text)
            if is_localization_ref(n, v)]
    for elem in root.iter():
        for name, value in elem.attrib.items():
            if is_localization_ref(name, value):
                refs.append((value.strip(), name))
    return refs


def is_loc_pak(rel):
    parts = rel.replace("\\", "/").lower().split("/")
    return (
        len(parts) >= 2
        and parts[-2] == "localization"
        and parts[-1].endswith("_xml.pak")
    )


def is_loc_xml(inner):
    name = inner.replace("\\", "/").rsplit("/", 1)[-1].lower()
    return name.startswith("text") and name.endswith(".xml")


def collect(entries, lua):
    """entries: iterable of (relpath, bytes-or-None, pakname-or-None).

    Returns (own_keys, refs) where refs maps key -> [count, example].
    Only .xml/.lua entry bytes are ever read by callers.
    """
    own, refs = set(), {}
    for rel, data, pak in entries:
        low = rel.replace("\\", "/").lower()
        if data is None:
            continue
        if pak and is_loc_pak(pak):
            if is_loc_xml(rel):
                own |= table_keys(data)
            continue
        if low.startswith("localization/") and low.endswith(".xml"):
            own |= table_keys(data)
            continue
        if low.endswith(".xml"):
            source = f"{pak}:{rel}" if pak else rel
            for key, attr in referenced_keys(data):
                slot = refs.setdefault(key, [0, f"{source} @{attr}"])
                slot[0] += 1
        elif lua and low.endswith(".lua"):
            source = f"{pak}:{rel}" if pak else rel
            for key in LUA_KEY.findall(data.decode("utf-8", "replace")):
                slot = refs.setdefault(key, [0, f"{source} (lua)"])
                slot[0] += 1
    return own, refs


def mod_entries(folder):
    """Yield (relpath, bytes, pak) for xml/lua in a mod folder."""
    for base, _dirs, files in os.walk(folder):
        for name in sorted(files):
            path = os.path.join(base, name)
            rel = os.path.relpath(path, folder)
            low = name.lower()
            if low.endswith(".pak"):
                try:
                    archive = zipfile.ZipFile(path)
                except zipfile.BadZipFile:
                    print(f"warning: unreadable pak {path}", file=sys.stderr)
                    continue
                for inner in archive.namelist():
                    if inner.lower().endswith((".xml", ".lua")):
                        yield inner, archive.read(inner), rel
            elif low.endswith((".xml", ".lua")):
                with open(path, "rb") as handle:
                    yield rel, handle.read(), None


def find_mods(path):
    """[(display_name, folder)] for a mod folder or Mods folder."""
    if os.path.isfile(os.path.join(path, "mod.manifest")):
        return [(os.path.basename(os.path.normpath(path)), path)]
    mods = []
    for name in sorted(os.listdir(path)):
        sub = os.path.join(path, name)
        if os.path.isdir(sub) and os.path.isfile(
            os.path.join(sub, "mod.manifest")
        ):
            mods.append((name, sub))
    return mods


def vanilla_keys(game_dir):
    """All keys in vanilla Localization/*_xml.pak (union)."""
    loc = game_dir
    if os.path.basename(os.path.normpath(game_dir)).lower() != "localization":
        for name in os.listdir(game_dir):
            if name.lower() == "localization":
                loc = os.path.join(game_dir, name)
                break
    keys = set()
    if not os.path.isdir(loc):
        print(f"warning: no Localization folder under {game_dir}",
              file=sys.stderr)
        return keys
    for name in sorted(os.listdir(loc)):
        path = os.path.join(loc, name)
        if name.lower().endswith("_xml.pak") and os.path.isfile(path):
            try:
                archive = zipfile.ZipFile(path)
            except zipfile.BadZipFile:
                print(f"warning: unreadable pak {path}", file=sys.stderr)
                continue
            for inner in archive.namelist():
                if is_loc_xml(inner):
                    keys |= table_keys(archive.read(inner))
        elif name.lower().endswith(".xml") and os.path.isfile(path):
            with open(path, "rb") as handle:
                keys |= table_keys(handle.read())
    return keys


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("input", help="mod folder, Mods folder, or zip")
    parser.add_argument("--vanilla", metavar="KCD2_DIR",
                        help="exclude keys present in vanilla localization")
    parser.add_argument("--lua", action="store_true",
                        help="also scan quoted ui_* strings in Lua")
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--strict", action="store_true",
                        help="exit 1 if any key remains missing")
    args = parser.parse_args()

    vanilla = vanilla_keys(args.vanilla) if args.vanilla else set()
    mode = "excluding vanilla" if args.vanilla else "not in mod (vanilla included)"

    tmp = None
    root = args.input
    if os.path.isfile(root) and root.lower().endswith(".zip"):
        tmp = tempfile.TemporaryDirectory()
        with zipfile.ZipFile(root) as archive:
            archive.extractall(tmp.name)
        root = tmp.name
    if not os.path.isdir(root):
        print(f"error: {args.input} is not a folder or zip", file=sys.stderr)
        return 2
    mods = find_mods(root)
    if not mods:
        print(f"error: no mod (mod.manifest) found under {args.input}",
              file=sys.stderr)
        return 2

    report, total_missing = [], 0
    for name, folder in mods:
        own, refs = collect(mod_entries(folder), args.lua)
        missing = sorted(k for k in refs if k not in own and k not in vanilla)
        in_vanilla = sorted(
            k for k in refs if k not in own and k in vanilla)
        total_missing += len(missing)
        report.append({
            "mod": name,
            "referenced": len(refs),
            "defined_in_mod": len(own),
            "missing": [
                {"key": k, "refs": refs[k][0], "example": refs[k][1]}
                for k in missing
            ],
            "missing_but_in_vanilla": in_vanilla,
        })

    if args.json:
        print(json.dumps(
            {"mode": mode, "vanilla_keys": len(vanilla), "mods": report},
            indent=2, ensure_ascii=False))
    else:
        print(f"mode: {mode}"
              + (f" ({len(vanilla)} vanilla keys)" if args.vanilla else ""))
        for mod in report:
            print(f"\n{mod['mod']}: {mod['referenced']} referenced, "
                  f"{mod['defined_in_mod']} defined in mod, "
                  f"{len(mod['missing'])} missing"
                  + (f", {len(mod['missing_but_in_vanilla'])} covered by vanilla"
                     if args.vanilla else ""))
            for item in mod["missing"]:
                print(f"  {item['key']}  (x{item['refs']}, {item['example']})")
        print(f"\n{len(report)} mod(s), {total_missing} missing key(s) total")
    if tmp:
        tmp.cleanup()
    return 1 if args.strict and total_missing else 0


if __name__ == "__main__":
    sys.exit(main())
