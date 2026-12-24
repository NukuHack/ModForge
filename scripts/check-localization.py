#!/usr/bin/env python3
"""Checks assets/localization/*.xml (embedded in the binary).

  * every file is well-formed UTF-8 XML in the Table/Row/Cell layout
  * no key appears twice in a file
  * every "ui_..." key used in the Rust code exists in English.xml
  * every English key is used in code (no dead keys) and present in
    every other language (100% coverage is the goal, not a gate)
  * {0}/{1} placeholders in a translation match the English string for
    that key (a mismatch would show raw "{0}" or drop an argument)

Per-language coverage is printed; 100% is suggested, not required:
a missing key is a warning (runtime falls back to English).
Placeholder mismatches, extra keys, and unused/missing English keys
are errors.

Exit code 1 on any error, so CI fails. Run locally:  python3 scripts/check-localization.py
"""
import collections
import glob
import re
import sys
import xml.dom.minidom as minidom

ROOT = __file__.rsplit("scripts", 1)[0] or "./"
errors = []
warnings = []
# name -> {key: value}
languages = {}


def cell_text(cell):
    return "".join(
        node.data for node in cell.childNodes if node.nodeType == node.TEXT_NODE
    )


for path in sorted(glob.glob(ROOT + "assets/localization/*.xml")):
    name = path.rsplit("/", 1)[-1]
    try:
        doc = minidom.parse(path)
    except Exception as e:  # noqa: BLE001 - any parse problem is reported
        errors.append(f"{name}: not well-formed: {e}")
        continue
    entries = {}
    keys = []
    for row in doc.getElementsByTagName("Row"):
        cells = row.getElementsByTagName("Cell")
        if len(cells) < 3:
            errors.append(f"{name}: row with fewer than 3 cells near {cells[0].firstChild.data if cells and cells[0].firstChild else '?'}")
            continue
        if cells[0].firstChild:
            key = cells[0].firstChild.data
            keys.append(key)
            entries[key] = cell_text(cells[2])
    for key, count in collections.Counter(keys).items():
        if count > 1:
            errors.append(f"{name}: key '{key}' appears {count} times")
    languages[name] = entries

english = languages.get("English.xml", {})
english_keys = set(english)
if not english_keys:
    errors.append("English.xml is missing or empty")

placeholder_re = re.compile(r"\{\d+\}")
english_placeholders = {
    key: set(placeholder_re.findall(value)) for key, value in english.items()
}
coverage = []
for name, entries in sorted(languages.items()):
    if name == "English.xml":
        continue
    present = english_keys & set(entries)
    for key in sorted(english_keys - set(entries)):
        warnings.append(f"{name}: missing key '{key}'")
    for key in sorted(set(entries) - english_keys):
        errors.append(f"{name}: key '{key}' is not in English.xml")
    pct = 100.0 * len(present) / len(english_keys) if english_keys else 0.0
    coverage.append((name, len(present), pct))
    for key in sorted(present):
        want = english_placeholders[key]
        got = set(placeholder_re.findall(entries[key]))
        if got != want:
            errors.append(
                f"{name}: key '{key}' placeholders {sorted(got) or 'none'} "
                f"do not match English {sorted(want) or 'none'}"
            )

used = collections.defaultdict(set)
key_re = re.compile(r'"(ui_[A-Za-z0-9_]+)"')
for rs in glob.glob(ROOT + "crates/**/*.rs", recursive=True):
    if "/tests/" in rs or "/data_tables/" in rs or "/formats/" in rs or rs.endswith(("data_tables.rs", "formats.rs", "_tests.rs")):
        # data_tables/formats hold game table/element names
        # (ui_local_maps, ui_group are game data, not UI keys);
        # *_tests.rs fixtures likewise use game ids
        # (ui_inv_item_weapon_shield is an ItemUiSound id)
        continue
    with open(rs, encoding="utf-8") as f:
        for key in key_re.findall(f.read()):
            used[key].add(rs.rsplit("/", 1)[-1])
# Dynamic keys: author_name_problem builds ui_name_<name> for these.
for name in ("henry", "hans", "hanush", "brabant", "divish"):
    used[f"ui_name_{name}"].add("mods.rs (dynamic)")
for key in sorted(english_keys - set(used)):
    errors.append(f"key '{key}' is in English.xml but never used in code")
for key, files in sorted(used.items()):
    if key not in english_keys:
        errors.append(f"key '{key}' is used in {', '.join(sorted(files))} but missing from English.xml")

for name, count, pct in coverage:
    print(f"coverage: {name}: {count}/{len(english_keys)} keys ({pct:.1f}%)")

if warnings:
    print("\n".join("WARNING: " + w for w in warnings))
if errors:
    print("\n".join("ERROR: " + e for e in errors))
    sys.exit(1)
print(f"localization ok: {len(glob.glob(ROOT + 'assets/localization/*.xml'))} files, {len(english_keys)} English keys, {len(used)} keys used in code")
