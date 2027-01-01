#!/usr/bin/env python3
"""Convert SKALD_SECTIONS from ModForge Rust to Blood.

Source: crates/modforge-parse/src/formats/skald_sections.rs
Target: skald_sections.blood (namespace modforge_parse.formats)

The table is verbatim game data: kinds and section lists are
kept exactly, including order (both levels sorted, which the
Rust tests assert and novel_shapes binary-searches).
"""
import re
import sys
from pathlib import Path

SRC = Path.home() / "workspace/ModForge/crates/modforge-parse/src/formats/skald_sections.rs"
DST = Path(__file__).resolve().parent.parent / "skald_sections.blood"


def main() -> int:
    text = SRC.read_text()
    # Entries: ("Kind", &["A", "B", ...]) possibly multi-line.
    entries = []
    for m in re.finditer(r'"([^"]+)",\s*&\[([^\]]*)\]', text, re.S):
        kind = m.group(1)
        sections = re.findall(r'"([^"]+)"', m.group(2))
        entries.append((kind, sections))
    if not entries:
        print("no entries parsed", file=sys.stderr)
        return 1
    kinds = [k for k, _ in entries]
    assert kinds == sorted(kinds), "kinds not sorted"
    for kind, sections in entries:
        assert sections == sorted(sections), f"sections not sorted: {kind}"

    out = []
    out.append("/// Known Skald entry sections per kind, ported verbatim")
    out.append("/// from `crates/modforge-parse/src/formats/skald_sections.rs`")
    out.append("/// in ModForge (Rust) by `scripts/convert_skald_sections.py`.")
    out.append("/// Kinds and section lists are sorted tables;")
    out.append("/// `SkaldDatabase.novel_shapes` binary-searches them.")
    out.append("namespace modforge_parse.formats")
    out.append("")
    out.append(f"pub const SKALD_SECTIONS: [(str, Vec<str>); {len(entries)}] = [")
    for kind, sections in entries:
        inner = ", ".join(f'"{s}"' for s in sections)
        out.append(f'    ("{kind}", [{inner}]),')
    out.append("]")
    out.append("")
    DST.write_text("\n".join(out))
    total = sum(len(s) for _, s in entries)
    print(f"wrote {DST}: {len(entries)} kinds, {total} sections")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
