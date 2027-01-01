#!/usr/bin/env python3
"""Extract the KNOWN_* shape tables from material.rs as Blood.

Usage: convert_known_tables.py [material.rs] > known_tables.blood.inc
The tables must stay sorted (binary search in util.sorted_contains);
this script refuses to emit an unsorted table.
"""
import re
import sys
from pathlib import Path

src = Path(sys.argv[1] if len(sys.argv) > 1 else
           Path.home() / "workspace/ModForge/crates/modforge-parse/src/material.rs")
text = src.read_text()

for name in ["KNOWN_MATERIAL_ATTRS", "KNOWN_SHADERS", "KNOWN_TEXTURE_ATTRS",
             "KNOWN_TEXTURE_MAPS", "KNOWN_PUBLIC_PARAMS", "KNOWN_TEXMOD_ATTRS",
             "KNOWN_VERTEX_DEFORM_ATTRS"]:
    m = re.search(rf"const {name}: &\[&str\] = &\[(.*?)\];", text, re.S)
    if not m:
        sys.exit(f"table {name} not found")
    entries = re.findall(r'"([^"]*)"', m.group(1))
    if entries != sorted(entries):
        sys.exit(f"table {name} is not sorted in the Rust source")
    print(f"priv const {name}: [str; {len(entries)}] = [")
    for e in entries:
        print(f'    "{e}",')
    print("]")
