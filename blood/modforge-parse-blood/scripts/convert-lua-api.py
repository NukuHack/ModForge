#!/usr/bin/env python3
"""Convert ModForge's generated Lua API table from Rust to Blood.

Reads the `API_FUNCTIONS` rows between the GENERATED markers in
`crates/modforge-parse/src/lua_api.rs` (produced there by
`scripts/gen-lua-api.py` from ScriptBind docs + vanilla call sites +
a lua_dump_state dump) and rewrites the matching GENERATED region
of `lua_api.blood` next to this script, preserving row order and
every field verbatim.

This is a one-shot porting converter, not the long-term generator:
retargeting `gen-lua-api.py` itself would mean changing only its
`render()` (Blood struct literals + `pub const ...: [ApiFunction; N]`
instead of `ApiFunction::new(...)` rows in a `&[...]` static),
its BEGIN/END marker text, the default `--file` path, and the
string escaper (`$` must become `$$` in Blood, where `$name`
interpolates). The three input loaders and merge rules are
language-neutral and need no changes.

Usage: python3 convert.py [path/to/lua_api.rs]
"""

import re
import sys
from pathlib import Path

HERE = Path(__file__).parent
DEFAULT_RUST = (
    HERE.parents[2]
    / "ModForge/crates/modforge-parse/src/lua_api.rs"
)
BEGIN = "// BEGIN GENERATED"
END = "// END GENERATED"


def parse_rust_string(text: str, i: int) -> tuple[str, int]:
    """Decode a Rust string literal starting at text[i] == '"'."""
    assert text[i] == '"'
    out = []
    i += 1
    while text[i] != '"':
        c = text[i]
        if c == "\\":
            esc = text[i + 1]
            simple = {"n": "\n", "r": "\r", "t": "\t", "\\": "\\",
                      '"': '"', "'": "'", "0": "\0"}
            if esc in simple:
                out.append(simple[esc])
                i += 2
            elif esc == "u" and text[i + 2] == "{":
                j = text.index("}", i)
                out.append(chr(int(text[i + 3:j].replace("_", ""), 16)))
                i = j + 1
            elif esc == "x":
                out.append(chr(int(text[i + 2:i + 4], 16)))
                i += 4
            else:
                raise ValueError(f"unsupported Rust escape \\{esc}")
        else:
            out.append(c)
            i += 1
    return "".join(out), i + 1


def parse_rows(source: str) -> list[tuple[str, str, str, str, bool, int]]:
    begin = source.index(BEGIN)
    end = source.index(END)
    region = source[begin:end]
    rows = []
    for m in re.finditer(r"ApiFunction::new\(", region):
        i = m.end()
        fields = []
        for _ in range(4):
            while region[i] in " \t\r\n,":
                i += 1
            value, i = parse_rust_string(region, i)
            fields.append(value)
        tail = re.match(r"\s*,\s*(true|false)\s*,\s*(\d+)\s*\)", region[i:])
        if not tail:
            raise ValueError(f"unparseable row tail at {region[i:i + 60]!r}")
        rows.append((*fields, tail.group(1) == "true", int(tail.group(2))))
    return rows


def blood_str(text: str) -> str:
    escaped = (
        text.replace("\\", "\\\\")
        .replace('"', '\\"')
        .replace("$", "$$")  # Blood interpolates $name in strings
        .replace("\n", "\\n")
        .replace("\r", "\\r")
        .replace("\t", "\\t")
    )
    return '"' + escaped + '"'


def render(rows) -> str:
    tables = len({r[0] for r in rows})
    lines = [
        f"{BEGIN} (convert.py, from ModForge lua_api.rs) — "
        f"{len(rows)} functions, {tables} tables. Do not hand-edit.",
        f"pub const API_FUNCTIONS: [ApiFunction; {len(rows)}] = [",
    ]
    for table, name, signature, summary, confirmed, uses in rows:
        lines.append(
            "    ApiFunction { "
            f"table: {blood_str(table)}, name: {blood_str(name)}, "
            f"signature: {blood_str(signature)}, "
            f"summary: {blood_str(summary)}, "
            f"confirmed: {str(confirmed).lower()}, uses: {uses} }},"
        )
    lines += ["]", END]
    return "\n".join(lines)


def main() -> None:
    rust_path = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_RUST
    rows = parse_rows(rust_path.read_text(encoding="utf-8"))
    if not rows:
        sys.exit("no ApiFunction rows found")
    keys = [(r[0], r[1]) for r in rows]
    if keys != sorted(keys) or len(set(keys)) != len(keys):
        sys.exit("rows are not strictly sorted by (table, name)")
    blood_path = HERE / "lua_api.blood"
    source = blood_path.read_text(encoding="utf-8")
    begin = source.index(BEGIN)
    end = source.index(END) + len(END)
    blood_path.write_text(
        source[:begin] + render(rows) + source[end:], encoding="utf-8")
    print(f"wrote {len(rows)} functions, "
          f"{len({r[0] for r in rows})} tables, "
          f"{sum(r[4] for r in rows)} confirmed -> {blood_path}")


if __name__ == "__main__":
    main()
