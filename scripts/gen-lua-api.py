#!/usr/bin/env python3
"""Generate the Lua API table in crates/modforge-parse/src/lua_api.rs.

Input is a TSV with a header row. Recognised columns:

    table       Lua-facing table name, e.g. System   (required)
    function    function name, e.g. LogAlways        (required)
    signature   full signature, e.g. System.LogAlways(message)
    summary     one-line description (may be empty)
    confirmed   y/n: verified to exist in the retail game
                (or a `retail` column containing "confirmed")
    uses        rough call-site count for ranking
                (or `vanilla_uses` + `mod_uses` columns, summed)

The TSV is derived from Warhorse's official ScriptBind documentation
shipped with the KCD2 Modding Tools
(Tools/modding/docs/script_bind/script_bind.zip), cross-checked against
retail usage. Rows with table "?" (unattributed binds) are skipped, as
are junk summaries the docs generator produced ("This is X, a member
of class ..."). Duplicate (table, function) rows keep the confirmed,
most-used, longest-signature variant.

Usage:
    python3 scripts/gen-lua-api.py api.tsv [--file path/to/lua_api.rs]
"""

import argparse
import csv
import re
import sys
from pathlib import Path

IDENT = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
JUNK_SUMMARY = re.compile(r"^This is \w+, a member of class")
BEGIN = "// BEGIN GENERATED"
END = "// END GENERATED"


def rust_str(text: str) -> str:
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def clean_summary(summary: str, name: str) -> str:
    summary = " ".join(summary.split())
    if not summary or summary == name or JUNK_SUMMARY.match(summary):
        return ""
    if len(summary) > 160:
        summary = summary[:157].rsplit(" ", 1)[0] + "..."
    return summary


def load_rows(path: Path) -> list[dict]:
    with path.open(newline="", encoding="utf-8") as fh:
        reader = csv.DictReader(fh, delimiter="\t")
        if reader.fieldnames is None or not {"table", "function"} <= set(reader.fieldnames):
            sys.exit("TSV needs at least `table` and `function` columns")
        best: dict[tuple[str, str], dict] = {}
        for row in reader:
            table = (row.get("table") or "").strip()
            name = (row.get("function") or "").strip()
            if not IDENT.match(table) or not IDENT.match(name):
                continue
            signature = " ".join((row.get("signature") or "").split())
            if not re.match(rf"(\w+[.:])?{re.escape(name)}\(", signature):
                signature = f"{table}.{name}(...)"
            confirmed = (row.get("confirmed") or "").strip().lower() in ("y", "yes", "true", "1")
            if not confirmed and "retail" in row:
                confirmed = (row.get("retail") or "").strip() == "confirmed"
            uses = 0
            for col in ("uses", "vanilla_uses", "mod_uses"):
                try:
                    uses += int(row.get(col) or 0)
                except ValueError:
                    pass
            entry = {
                "table": table,
                "name": name,
                "signature": signature,
                "summary": clean_summary(row.get("summary") or "", name),
                "confirmed": confirmed,
                "uses": uses,
            }
            key = (table, name)
            old = best.get(key)
            rank = (entry["confirmed"], entry["uses"], len(entry["signature"]))
            if old is None or rank > (old["confirmed"], old["uses"], len(old["signature"])):
                best[key] = entry
    return [best[key] for key in sorted(best)]


def render(rows: list[dict]) -> str:
    lines = [
        f"{BEGIN} (scripts/gen-lua-api.py) — {len(rows)} functions, "
        f"{len({r['table'] for r in rows})} tables. Do not hand-edit.",
        "pub static API_FUNCTIONS: &[ApiFunction] = &[",
    ]
    for r in rows:
        args = [
            rust_str(r["table"]),
            rust_str(r["name"]),
            rust_str(r["signature"]),
            rust_str(r["summary"]),
            str(r["confirmed"]).lower(),
            str(r["uses"]),
        ]
        one = f"    ApiFunction::new({', '.join(args)}),"
        if len(one) <= 100:
            lines.append(one)
        else:
            lines.append(f"    ApiFunction::new({args[0]}, {args[1]},")
            rest = f"        {args[2]}, {args[3]}, {args[4]}, {args[5]}),"
            if len(rest) <= 100:
                lines.append(rest)
            else:
                lines.append(f"        {args[2]},")
                lines.append(f"        {args[3]}, {args[4]}, {args[5]}),")
    lines += ["];", END]
    return "\n".join(lines)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tsv", type=Path)
    parser.add_argument(
        "--file",
        type=Path,
        default=Path(__file__).parent.parent / "crates/modforge-parse/src/lua_api.rs",
    )
    args = parser.parse_args()

    rows = load_rows(args.tsv)
    if not rows:
        sys.exit("no usable rows in TSV")
    source = args.file.read_text(encoding="utf-8")
    begin = source.index(BEGIN)
    end = source.index(END) + len(END)
    args.file.write_text(source[:begin] + render(rows) + source[end:], encoding="utf-8")
    print(f"wrote {len(rows)} functions / {len({r['table'] for r in rows})} tables to {args.file}")


if __name__ == "__main__":
    main()
