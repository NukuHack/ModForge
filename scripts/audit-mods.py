#!/usr/bin/env python3
"""Audit a folder of KCD2 mods (or a zip of one) for manual-editing damage.

Born from checking a hand-edited Mods folder before ModForge was
usable; the checks are the ones that actually fired there:

  * manifest present, modid present and matching the modid rule
    (^[a-z][a-z0-9_]{0,63}$), folder name vs modid mismatch
  * <supports> versions: missing entirely, or broad wildcards
    (1.*, 1.5*) that claim untested future game versions
  * more than one Data/*.pak (game loads them all, Steam
    Workshop allows a single Data pak per mod)
  * 0-byte .tbl entries (vanilla-named ones crash KCD2 1.5.6
    startup; __<mod> patch shadows are harmless but listed)
  * the same inner path shipped by several paks of one mod
    (load order silently picks one; localization text__*.xml
    repeats across language paks are normal and skipped)
  * header-only mod.cfg leftovers (<=220 bytes, comment-only)
  * unreadable .pak files, duplicate modids across the folder

Optionally also runs `ModForge --validate` per mod and aggregates
its error/warning/info counts and finding kinds:

  python3 scripts/audit-mods.py ~/Games/KCD2/Mods
  python3 scripts/audit-mods.py mods-backup.zip --validate ./target/debug/ModForge
  python3 scripts/audit-mods.py ~/Games/KCD2/Mods --json

Exit code 1 when any mod has an error-level finding (no manifest,
bad modid, unreadable pak, duplicate modid, validator errors),
0 otherwise. Warnings never fail the run: warn, don't block.
"""
import argparse
import collections
import json
import os
import re
import subprocess
import sys
import tempfile
import zipfile

MODID_RULE = re.compile(r"^[a-z][a-z0-9_]{0,63}$")
HEADER_ONLY_CFG_MAX = 220


def audit_mod(path):
    """Return (modid, errors, warnings) for one mod folder."""
    folder = os.path.basename(os.path.normpath(path))
    errors, warnings = [], []
    modid = None
    manifest = os.path.join(path, "mod.manifest")
    if not os.path.isfile(manifest):
        errors.append("no mod.manifest")
    else:
        text = open(manifest, encoding="utf-8", errors="replace").read()
        match = re.search(r"<modid>([^<]*)</modid>", text)
        modid = match.group(1).strip() if match else None
        if not modid:
            errors.append("manifest has no <modid>")
        elif not MODID_RULE.match(modid):
            errors.append(f"modid {modid!r} breaks the modid rule")
        elif modid.lower() != folder.lower():
            warnings.append(f"folder name != modid ({modid})")
        supports = re.search(r"<supports>(.*?)</supports>", text, re.S)
        versions = (
            re.findall(r"<version>([^<]*)</version>", supports.group(1))
            if supports
            else []
        )
        if not versions:
            warnings.append("no <supports> version in manifest")
        elif any("*" in v for v in versions):
            warnings.append(f"broad supports version(s): {', '.join(versions)}")

    data_paks = []
    inner_paths = collections.defaultdict(set)
    for dirpath, _dirs, files in os.walk(path):
        for name in files:
            full = os.path.join(dirpath, name)
            rel = os.path.relpath(full, path)
            if name.lower().endswith(".pak"):
                if os.path.basename(dirpath).lower() == "data":
                    data_paks.append(rel)
                try:
                    with zipfile.ZipFile(full) as pak:
                        for entry in pak.infolist():
                            inner = entry.filename.lower()
                            inner_paths[inner].add(rel)
                            if inner.endswith(".tbl") and entry.file_size == 0:
                                kind = (
                                    "patch shadow, harmless"
                                    if "__" in os.path.basename(inner)
                                    else "VANILLA-NAMED, crashes KCD2 1.5.6 startup"
                                )
                                warnings.append(
                                    f"0-byte .tbl {rel}:{entry.filename} ({kind})"
                                )
                except (zipfile.BadZipFile, OSError) as exc:
                    errors.append(f"unreadable pak {rel}: {exc}")
            elif name.lower() == "mod.cfg" and os.path.getsize(full) <= HEADER_ONLY_CFG_MAX:
                warnings.append(
                    f"{rel} is {os.path.getsize(full)} bytes (header-only leftover?)"
                )

    if len(data_paks) > 1:
        warnings.append(
            f"{len(data_paks)} Data paks (Steam Workshop allows one; "
            "Merge page Pak merge consolidates)"
        )
    duplicated = {
        inner: sorted(paks)
        for inner, paks in inner_paths.items()
        if len(paks) > 1 and not os.path.basename(inner).startswith("text__")
    }
    if duplicated:
        shown = ", ".join(sorted(duplicated)[:4])
        warnings.append(
            f"{len(duplicated)} inner path(s) in multiple paks "
            f"(load order picks one): {shown}"
        )
    return modid, errors, warnings


def validate_mod(binary, path):
    """Run ModForge --validate; return (errors, warnings, info, kinds)."""
    proc = subprocess.run(
        [binary, "--validate", path], capture_output=True, text=True
    )
    result = re.search(
        r"Result: (\d+) error\(s\), (\d+) warning\(s\), (\d+) info", proc.stdout
    )
    if not result:
        return None
    kinds = collections.Counter(
        re.findall(r"^(?:error|warning|info) \[([^\]]+)\]", proc.stdout, re.M)
    )
    return (*map(int, result.groups()), kinds)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("mods", help="Mods folder, or a .zip containing one")
    parser.add_argument(
        "--validate",
        metavar="MODFORGE_BIN",
        help="also run `ModForge --validate` per mod and aggregate findings",
    )
    parser.add_argument("--json", action="store_true", help="machine-readable report")
    args = parser.parse_args()

    root = args.mods
    tmp = None
    if os.path.isfile(root) and root.lower().endswith(".zip"):
        tmp = tempfile.TemporaryDirectory(prefix="audit-mods-")
        with zipfile.ZipFile(root) as archive:
            archive.extractall(tmp.name)
        root = tmp.name
        # A zip of the Mods folder itself nests one level; unwrap it.
        children = [os.path.join(root, c) for c in os.listdir(root)]
        if len(children) == 1 and os.path.isdir(children[0]) and not os.path.isfile(
            os.path.join(children[0], "mod.manifest")
        ):
            root = children[0]
    if not os.path.isdir(root):
        parser.error(f"{args.mods} is not a folder or zip")

    mods = sorted(
        name
        for name in os.listdir(root)
        if os.path.isdir(os.path.join(root, name))
    )
    report = {}
    seen_modids = collections.defaultdict(list)
    totals = [0, 0, 0]
    kinds = collections.Counter()
    failed = False
    for name in mods:
        path = os.path.join(root, name)
        modid, errors, warnings = audit_mod(path)
        if modid:
            seen_modids[modid].append(name)
        entry = {"modid": modid, "errors": errors, "warnings": warnings}
        if args.validate:
            validated = validate_mod(args.validate, path)
            if validated is None:
                entry["validate"] = "validator produced no result"
                failed = True
            else:
                v_errors, v_warnings, v_info, v_kinds = validated
                entry["validate"] = {
                    "errors": v_errors,
                    "warnings": v_warnings,
                    "info": v_info,
                    "kinds": dict(v_kinds),
                }
                totals[0] += v_errors
                totals[1] += v_warnings
                totals[2] += v_info
                kinds.update(v_kinds)
                failed = failed or v_errors > 0
        failed = failed or bool(errors)
        report[name] = entry

    duplicates = {m: names for m, names in seen_modids.items() if len(names) > 1}
    if duplicates:
        failed = True

    if args.json:
        print(
            json.dumps(
                {
                    "mods": report,
                    "duplicate_modids": duplicates,
                    "validate_totals": totals if args.validate else None,
                    "validate_kinds": dict(kinds) if args.validate else None,
                },
                indent=2,
            )
        )
    else:
        for name in mods:
            entry = report[name]
            notes = [f"ERROR: {e}" for e in entry["errors"]] + entry["warnings"]
            validated = entry.get("validate")
            if isinstance(validated, dict) and (
                validated["errors"] or validated["warnings"]
            ):
                notes.append(
                    f"validate: {validated['errors']}E "
                    f"{validated['warnings']}W {validated['info']}I "
                    f"{validated['kinds']}"
                )
            if notes:
                print(f"{name} | " + "; ".join(notes))
        for modid, names in sorted(duplicates.items()):
            print(f"DUPLICATE modid {modid}: {', '.join(names)}")
        clean = sum(
            1
            for entry in report.values()
            if not entry["errors"] and not entry["warnings"]
        )
        print(
            f"\n{len(mods)} mods, {clean} with no audit notes"
            + (
                f"; validator totals {totals[0]}E {totals[1]}W {totals[2]}I, "
                f"kinds {dict(kinds)}"
                if args.validate
                else ""
            )
        )
    if tmp:
        tmp.cleanup()
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
