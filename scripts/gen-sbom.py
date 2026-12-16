#!/usr/bin/env python3
"""Generate a CycloneDX SBOM from `cargo metadata`.

Usage: python3 scripts/gen-sbom.py [output.json]

Lists every non-workspace package in the resolved dependency
graph (all platforms, including build/dev) with its version,
licence expression and package URL. Deterministic: components
are sorted by name+version and no timestamp is embedded, so the
same Cargo.lock always produces the same file.
"""

import json
import subprocess
import sys


def main() -> int:
    out_path = sys.argv[1] if len(sys.argv) > 1 else "modforge-sbom.cdx.json"
    metadata = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--locked"],
            text=True,
        )
    )
    workspace = set(metadata["workspace_members"])
    components = []
    for pkg in metadata["packages"]:
        if pkg["id"] in workspace:
            continue
        component = {
            "type": "library",
            "name": pkg["name"],
            "version": pkg["version"],
            "purl": f"pkg:cargo/{pkg['name']}@{pkg['version']}",
        }
        if pkg.get("license"):
            component["licenses"] = [{"expression": pkg["license"]}]
        components.append(component)
    components.sort(key=lambda c: (c["name"], c["version"]))
    # Same name+version can appear once per source; dedupe.
    seen = set()
    unique = []
    for component in components:
        key = (component["name"], component["version"])
        if key not in seen:
            seen.add(key)
            unique.append(component)
    sbom = {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "name": "ModForge",
            },
            "tools": [{"vendor": "ModForge", "name": "gen-sbom.py"}],
        },
        "components": unique,
    }
    with open(out_path, "w", encoding="utf-8") as fh:
        json.dump(sbom, fh, indent=2, sort_keys=False)
        fh.write("\n")
    print(f"{out_path}: {len(unique)} components")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
