#!/usr/bin/env python3
"""Convert KNOWN_PROCEDURALS / KNOWN_COLLIDER_MODES from Rust adb.rs
to Blood const tables (printed to stdout for splicing into adb.blood).
Edit the Rust tables and re-run instead of editing rows by hand."""
import re
import sys

src = open(sys.argv[1]).read()

block = src[src.index("const KNOWN_PROCEDURALS"):src.index("const KNOWN_COLLIDER_MODES")]
# Entries: ("Kind", &["A", "B"]) possibly across lines.
entries = re.findall(r'\(\s*"([^"]*)",\s*&\[([^\]]*)\]\s*,?\s*\)', block, re.S)
print(f"priv const KNOWN_PROCEDURALS: [(str, Vec<str>); {len(entries)}] = [")
for kind, params in entries:
    names = re.findall(r'"([^"]*)"', params)
    joined = ", ".join(f'"{n}"' for n in names)
    print(f'    ("{kind}", [{joined}]),')
print("]")
print()
block = src[src.index("const KNOWN_COLLIDER_MODES"):]
block = block[: block.index("];")]
modes = re.findall(r'"([^"]*)"', block)
print(f"priv const KNOWN_COLLIDER_MODES: [str; {len(modes)}] = [")
for mode in modes:
    print(f'    "{mode}",')
print("]")
