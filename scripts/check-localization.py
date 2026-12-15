#!/usr/bin/env python3
"""Checks assets/localization/*.xml (embedded in the binary).

  * every file is well-formed UTF-8 XML in the Table/Row/Cell layout
  * no key appears twice in a file
  * every "ui_..." key used in the Rust code exists in English.xml (other languages fall back to English)

Exit code 1 on any problem, so CI fails. Run locally:  python3 scripts/check-localization.py
"""
import collections
import glob
import re
import sys
import xml.dom.minidom as minidom

ROOT = __file__.rsplit("scripts", 1)[0] or "./"
errors = []
english_keys = set()

for path in sorted(glob.glob(ROOT + "assets/localization/*.xml")):
    name = path.rsplit("/", 1)[-1]
    try:
        doc = minidom.parse(path)
    except Exception as e:  # noqa: BLE001 - any parse problem is reported
        errors.append(f"{name}: not well-formed: {e}")
        continue
    keys = []
    for row in doc.getElementsByTagName("Row"):
        cells = row.getElementsByTagName("Cell")
        if len(cells) < 3:
            errors.append(f"{name}: row with fewer than 3 cells near {cells[0].firstChild.data if cells and cells[0].firstChild else '?'}")
            continue
        if cells[0].firstChild:
            keys.append(cells[0].firstChild.data)
    for key, count in collections.Counter(keys).items():
        if count > 1:
            errors.append(f"{name}: key '{key}' appears {count} times")
    if name == "English.xml":
        english_keys = set(keys)

if not english_keys:
    errors.append("English.xml is missing or empty")

used = collections.defaultdict(set)
key_re = re.compile(r'"(ui_[a-z0-9_]+)"')
for rs in glob.glob(ROOT + "crates/**/*.rs", recursive=True):
    if "/tests/" in rs or rs.endswith("data_tables.rs"):
        # data_tables.rs holds game table/attribute names (ui_local_maps
        # is a game table, not a UI string key)
        continue
    with open(rs, encoding="utf-8") as f:
        for key in key_re.findall(f.read()):
            used[key].add(rs.rsplit("/", 1)[-1])
for key, files in sorted(used.items()):
    if key not in english_keys:
        errors.append(f"key '{key}' is used in {', '.join(sorted(files))} but missing from English.xml")

if errors:
    print("\n".join("ERROR: " + e for e in errors))
    sys.exit(1)
print(f"localization ok: {len(glob.glob(ROOT + 'assets/localization/*.xml'))} files, {len(english_keys)} English keys, {len(used)} keys used in code")
