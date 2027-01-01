#!/usr/bin/env python3
"""Convert ModForge's Rust game-XML shape registry to Blood.

Reads (read-only):
    ~/workspace/ModForge/crates/modforge-parse/src/formats/game_xml_registry.rs
Writes next to this script:
    game_xml_registry.blood

Every row, value, spelling (incl. misspellings like
``situation_frequencys``), row order, and the module comment is
preserved verbatim. The ``GameXmlShape`` type and the
``known_game_xml`` lookup live in the hand-written
``game_xml_shape.blood``; this script only emits the data table.

The parser is a strict tokenizer for the one shape the Rust file
has -- ``GameXmlShape::new(root, &[children], &[rows], bool, bool)``
rows inside one static slice -- and asserts row/string/bool counts
plus the sortedness the Rust test
``known_shape_tables_stay_sorted_for_binary_search`` pins (roots,
children, and rows all sorted, which the Blood binary search
relies on). Any other Rust syntax fails loudly instead of being
silently dropped.

Re-run after any Rust-side registry change:
    python3 convert.py
Then verify: blood check && blood test && blood lint
"""

import json
import re
import sys
from pathlib import Path

SRC = (
    Path.home()
    / "workspace/ModForge/crates/modforge-parse/src/formats/game_xml_registry.rs"
)
OUT = Path(__file__).resolve().parent / "game_xml_registry.blood"

TOKEN = re.compile(
    r"""
    (?P<ws>\s+)
  | (?P<comment>//!.*|//.*)
  | (?P<string>"(?:[^"\\]|\\.)*")
  | (?P<ident>[A-Za-z_][A-Za-z0-9_]*)
  | (?P<punct>::|&\[|.)
    """,
    re.VERBOSE,
)


def decode_rust_string(raw: str) -> str:
    """Decode the inside of a Rust string literal."""
    out, i = [], 0
    while i < len(raw):
        c = raw[i]
        if c != "\\":
            out.append(c)
            i += 1
            continue
        n = raw[i + 1]
        simple = {"n": "\n", "t": "\t", "r": "\r", "0": "\0", "\\": "\\", '"': '"', "'": "'"}
        if n in simple:
            out.append(simple[n])
            i += 2
        elif n == "u" and raw[i + 2] == "{":
            end = raw.index("}", i)
            out.append(chr(int(raw[i + 3 : end].replace("_", ""), 16)))
            i = end + 1
        elif n == "x":
            out.append(chr(int(raw[i + 2 : i + 4], 16)))
            i += 4
        else:
            raise ValueError(f"unknown escape \\{n} in {raw!r}")
    return "".join(out)


class Parser:
    def __init__(self, text: str):
        self.tokens = [
            (m.lastgroup, m.group())
            for m in TOKEN.finditer(text)
            if m.lastgroup not in ("ws", "comment")
        ]
        self.pos = 0
        self.strings = 0

    def peek(self):
        return self.tokens[self.pos] if self.pos < len(self.tokens) else (None, None)

    def next(self, kind=None, value=None):
        got_kind, got = self.peek()
        if kind is not None and got_kind != kind:
            raise ValueError(f"token {self.pos}: expected {kind}, got {got_kind} {got!r}")
        if value is not None and got != value:
            raise ValueError(f"token {self.pos}: expected {value!r}, got {got!r}")
        self.pos += 1
        return got

    def string(self) -> str:
        raw = self.next("string")
        self.strings += 1
        return decode_rust_string(raw[1:-1])

    def string_list(self) -> list:
        self.next("punct", "&[")
        out = []
        while self.peek() != ("punct", "]"):
            out.append(self.string())
            if self.peek() == ("punct", ","):
                self.next()
        self.next("punct", "]")
        return out

    def boolean(self) -> bool:
        word = self.next("ident")
        if word not in ("true", "false"):
            raise ValueError(f"expected bool, got {word!r}")
        return word == "true"


def parse_registry(text: str):
    p = Parser(text)
    # use super::GameXmlShape;
    for kind, value in [
        ("ident", "use"), ("ident", "super"), ("punct", "::"),
        ("ident", "GameXmlShape"), ("punct", ";"),
        # #[rustfmt::skip]
        ("punct", "#"), ("punct", "["), ("ident", "rustfmt"),
        ("punct", "::"), ("ident", "skip"), ("punct", "]"),
        # pub(super) static GAME_XML_REGISTRY: &[GameXmlShape] = &[
        ("ident", "pub"), ("punct", "("), ("ident", "super"), ("punct", ")"),
        ("ident", "static"), ("ident", "GAME_XML_REGISTRY"), ("punct", ":"),
        ("punct", "&["), ("ident", "GameXmlShape"), ("punct", "]"),
        ("punct", "="), ("punct", "&["),
    ]:
        p.next(kind, value)
    rows = []
    while p.peek() != ("punct", "]"):
        for kind, value in [
            ("ident", "GameXmlShape"), ("punct", "::"), ("ident", "new"),
            ("punct", "("),
        ]:
            p.next(kind, value)
        root = p.string()
        p.next("punct", ",")
        children = p.string_list()
        p.next("punct", ",")
        shape_rows = p.string_list()
        p.next("punct", ",")
        children_open = p.boolean()
        p.next("punct", ",")
        rows_open = p.boolean()
        p.next("punct", ")")
        p.next("punct", ",")
        rows.append((root, children, shape_rows, children_open, rows_open))
    p.next("punct", "]")
    p.next("punct", ";")
    if p.pos != len(p.tokens):
        raise ValueError(f"{len(p.tokens) - p.pos} trailing tokens unparsed")
    return rows, p.strings


def blood_string(s: str) -> str:
    return json.dumps(s, ensure_ascii=False)


def wrap_list(name: str, values: list, indent: str = "        ") -> list:
    """One `name: [...],` field, strings packed to ~100 columns."""
    if not values:
        return [f"{indent}{name}: [],"]
    lines = []
    cur = f"{indent}{name}: ["
    for i, v in enumerate(values):
        piece = blood_string(v) + ("," if i < len(values) - 1 else "")
        if len(cur) + 1 + len(piece) > 100 and not cur.endswith("["):
            lines.append(cur)
            cur = indent + "    " + piece
        else:
            cur += ("" if cur.endswith("[") else " ") + piece
    lines.append(cur + "],")
    return lines


HEADER = """/// Known game-XML shapes (split out of `formats.rs`): root tag,
/// known child tags, known row paths, and whether each set is open
/// (dynamic names allowed). Rows are data; diff them as data.
///
/// Ported verbatim from
/// `crates/modforge-parse/src/formats/game_xml_registry.rs` in
/// ModForge (Rust); generated by convert.py in this directory —
/// edit the Rust table and re-run it instead of editing rows
/// here by hand. The `GameXmlShape` type and the
/// `known_game_xml` lookup live in `game_xml_shape.blood`.
namespace modforge_parse.formats
"""


def main() -> int:
    text = SRC.read_text()
    rows, string_count = parse_registry(text)

    roots = [r[0] for r in rows]
    children_total = sum(len(r[1]) for r in rows)
    rows_total = sum(len(r[2]) for r in rows)
    open_children = sum(1 for r in rows if r[3])
    open_rows = sum(1 for r in rows if r[4])

    # Counts pinned against the Rust source at port time; if the
    # registry legitimately grows, update these with the diff.
    assert len(rows) == 116, len(rows)
    assert string_count == 3758, string_count
    assert children_total + rows_total + len(rows) == string_count
    # Sortedness the Rust test pins and binary search relies on.
    assert roots == sorted(roots), "roots not sorted"
    assert len(set(roots)) == len(roots), "duplicate roots"
    for root, children, shape_rows, _, _ in rows:
        assert children == sorted(children), f"{root} children not sorted"
        assert shape_rows == sorted(shape_rows), f"{root} rows not sorted"

    out = [HEADER]
    out.append(
        f"/// Known child/row shapes per root tag, from the full-game\n"
        f"/// `--audit-unused` of 2026-12-16. Regenerate when a new audit\n"
        f"/// shows new families; novel shapes are findings, not failures.\n"
        f"///\n"
        f"/// Kept sorted by root (test-asserted); `known_game_xml`\n"
        f"/// binary-searches it. Children and rows are sorted too.\n"
        f"pub const GAME_XML_REGISTRY: [GameXmlShape; {len(rows)}] = ["
    )
    for root, children, shape_rows, children_open, rows_open in rows:
        out.append("    GameXmlShape {")
        out.append(f"        root: {blood_string(root)},")
        out.extend(wrap_list("children", children))
        out.extend(wrap_list("rows", shape_rows))
        out.append(
            f"        children_open: {str(children_open).lower()}, "
            f"rows_open: {str(rows_open).lower()},"
        )
        out.append("    },")
    out.append("]")
    OUT.write_text("\n".join(out) + "\n")
    print(
        f"{OUT.name}: {len(rows)} shapes, {children_total} children, "
        f"{rows_total} rows, {string_count} strings, "
        f"{open_children} children_open, {open_rows} rows_open"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
