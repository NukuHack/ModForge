#!/usr/bin/env python3
"""Generate the Lua API table in crates/modforge-parse/src/lua_api.rs.

Three input sources merge into one table, deduplicated by
(table, function):

- TSV files (positional): vanilla call sites from
  `scripts/extract-lua-api.py`; the committed snapshot is
  `scripts/lua-api-vanilla.tsv`. Columns: table, function, signature,
  summary, confirmed (y/n, or a `retail` column containing
  "confirmed"), uses (or `vanilla_uses` + `mod_uses`, summed).
- `--script-bind DIR`: Warhorse's official ScriptBind documentation
  (the `script_bind_2025_01_14` HTML tree shipped with the KCD2
  Modding Tools; mirrors: muyuanjin/kcd2-mod-docs,
  tkhquang.github.io/KCD2Tools/script_bind). Only per-method pages
  whose C++ signature takes `IFunctionHandler` are Lua binds; the
  `Syntax:` line gives the Lua signature. ScriptBind signatures win
  over TSV ones (real parameter names instead of inferred hints),
  except that a vanilla colon prefix (`soul:AddBuff`) is kept with
  the documented parameter list. Description prose is deliberately
  not copied: names and signatures are facts, the docs text is not
  ours to redistribute, so summaries only come from the TSV/manual
  rows.
- `--lua-state FILE`: a `lua_dump_state` dump (`LuaState_Sorted.txt`
  or `luastate.txt` from the same mirrors). Top-level tables in the
  dump confirm documented functions exist in a running game, and
  functions of already-known global tables that the docs miss are
  added with a `(...)` signature. Object-method tables (Soul, Dog,
  ...) are excluded: their dump tables are Lua entity classes, not
  the bind surface.

Merge rules: confirmed = any source confirms, uses = max TSV count,
summary = longest TSV summary, signature = ScriptBind, then TSV,
then dump, preferring a real parameter list over `(...)` within a
source. Rows with table "?" (unattributed binds) are skipped, as are
junk summaries ("This is X, a member of class ...").

Regenerate the shipped table (docs checkout beside the repo):

    python3 scripts/gen-lua-api.py scripts/lua-api-vanilla.tsv \
        --script-bind ../kcd2-mod-docs/script_bind_2025_01_14 \
        --lua-state ../kcd2-mod-docs/lua_dump_state/LuaState_Sorted.txt

Usage:
    python3 scripts/gen-lua-api.py [api.tsv ...] [--script-bind DIR]
        [--lua-state FILE] [--file path/to/lua_api.rs]
"""

import argparse
import csv
import html
import re
import sys
from pathlib import Path

IDENT = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
JUNK_SUMMARY = re.compile(r"^This is \w+, a member of class")
BEGIN = "// BEGIN GENERATED"
END = "// END GENERATED"

# ScriptBind class name -> Lua table, where stripping the
# CScriptBind/C_ScriptBind prefix is not enough. Learned from the
# `Syntax:` receivers in the 2025-01-14 docs.
CLASS_TABLE_RENAMES = {
    "Dialog": "DialogModule",
    "Environment": "EnvironmentModule",
    "Quest": "QuestSystem",
    "RPGModule": "RPG",
    "Shop": "Shops",
}

# Object-method tables: completions show the conventional instance
# variable with a colon, like the vanilla extractor's signatures.
OBJECT_INSTANCES = {
    "AlchemyTable": "alchemyTable",
    "AnimDoor": "animDoor",
    "CarryableItem": "carryableItem",
    "CarryItemPile": "carryItemPile",
    "Dog": "dog",
    "Horse": "horse",
    "Human": "human",
    "InteractionPoint": "interactionPoint",
    "InteractionTrigger": "interactionTrigger",
    "InteractiveObject": "interactiveObject",
    "Inventory": "inventory",
    "Item": "item",
    "LockBase": "lockBase",
    "PickableItem": "item",
    "Player": "player",
    "SmartObject": "smartObject",
    "Soul": "soul",
    "Stash": "stash",
}

# Instance variables the docs use as Syntax receivers, mapped back to
# their table so a stray receiver never invents a new table.
INSTANCE_TABLES = {v: k for k, v in OBJECT_INSTANCES.items()}
INSTANCE_TABLES.update({"actor": "Actor", "customer": "Soul", "entity": "Entity",
                        "rpg": "RPG"})

# C++-only lifecycle helpers that are not Lua binds even when a page
# happens to mention IFunctionHandler.
SKIP_METHODS = {"GetMemoryUsage", "Release"}

# Parameter type words stripped from documented signatures
# ("string buff_id" -> "buff_id"). A leading capitalised token is
# also treated as a type ("Vec3 pos" -> "pos").
PARAM_TYPES = {
    "bool", "char", "const", "double", "float", "int", "long",
    "short", "signed", "string", "unsigned", "void",
}

SOURCE_RANK = {"lua_state": 1, "tsv": 2, "script_bind": 3}


def rust_str(text: str) -> str:
    escaped = (text.replace("\\", "\\\\").replace('"', '\\"')
               .replace("\n", "\\n").replace("\r", "\\r").replace("\t", "\\t"))
    return '"' + escaped + '"'


def clean_summary(summary: str, name: str) -> str:
    summary = " ".join(summary.split())
    if not summary or summary == name or JUNK_SUMMARY.match(summary):
        return ""
    if len(summary) > 160:
        summary = summary[:157].rsplit(" ", 1)[0] + "..."
    return summary


def signature_params(signature: str) -> str:
    """The `(...)` part of a signature, or '' when there is none."""
    start = signature.find("(")
    return signature[start:] if start >= 0 else ""


def signature_prefix(signature: str) -> str:
    start = signature.find("(")
    return signature[:start] if start >= 0 else signature


def entry(table, name, signature, summary="", confirmed=False, uses=0,
          source="tsv"):
    return {
        "table": table, "name": name, "signature": signature,
        "summary": summary, "confirmed": confirmed, "uses": uses,
        "source": source,
    }


def merge_entries(entries: list[dict]) -> list[dict]:
    """Dedupe by (table, function) under the module-doc merge rules."""
    best: dict[tuple[str, str], dict] = {}
    for e in entries:
        key = (e["table"], e["name"])
        old = best.get(key)
        if old is None:
            best[key] = dict(e)
            continue
        # Signature: higher source wins; a real parameter list beats
        # `(...)` from a higher source; longer wins ties. A vanilla
        # colon prefix survives a documented parameter list.
        def sig_rank(x):
            # A real parameter list beats `(...)` and a documented
            # `()` beats nothing, but vanilla's observed optional
            # argument beats a documented `()` (overloads exist).
            params = signature_params(x["signature"])
            tier = 0 if params == "(...)" else 1 if params == "()" else 2
            return (tier, SOURCE_RANK[x["source"]], len(x["signature"]))

        winner, loser = (e, old) if sig_rank(e) > sig_rank(old) else (old, e)
        signature = winner["signature"]
        win_prefix = signature_prefix(signature)
        lose_prefix = signature_prefix(loser["signature"])
        if ":" in lose_prefix and ":" not in win_prefix:
            signature = lose_prefix + signature_params(signature)
        old["signature"] = signature
        old["source"] = winner["source"]
        old["confirmed"] = old["confirmed"] or e["confirmed"]
        old["uses"] = max(old["uses"], e["uses"])
        if len(e["summary"]) > len(old["summary"]):
            old["summary"] = e["summary"]
    return [best[key] for key in sorted(best)]


def load_tsv(path: Path) -> list[dict]:
    entries = []
    with path.open(newline="", encoding="utf-8") as fh:
        reader = csv.DictReader(fh, delimiter="\t")
        if reader.fieldnames is None or not {"table", "function"} <= set(reader.fieldnames):
            sys.exit(f"{path}: TSV needs at least `table` and `function` columns")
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
            entries.append(entry(
                table, name, signature,
                clean_summary(row.get("summary") or "", name),
                confirmed, uses, "tsv"))
    return entries


# --- script_bind HTML -------------------------------------------------

PAGE_NAME = re.compile(
    r"^(?P<cls>.+?)__(?P<method>[A-Za-z_]\w*)@IFunctionHandler[^/]*\.html?$")
SYNTAX_LINE = re.compile(r"Syntax::?\s*(.*?)(?:</p>|<br\s*/?>)", re.S)
PARAM_CELL = re.compile(r'<div class="Element243">\s*(.*?)\s*</div>', re.S)
TAG = re.compile(r"<[^>]+>")


def class_to_table(cls: str) -> str:
    table = cls
    for prefix in ("CScriptBind_", "C_ScriptBind_", "CScriptBind",
                   "C_ScriptBind", "C_"):
        if table.startswith(prefix):
            table = table[len(prefix):]
            break
    if table.endswith("ScriptBind"):
        table = table[:-len("ScriptBind")]
    return CLASS_TABLE_RENAMES.get(table, table)


def strip_tags(text: str) -> str:
    return " ".join(html.unescape(TAG.sub(" ", text)).split())


def clean_param(param: str, index: int) -> tuple[str, bool]:
    """One documented parameter -> (display, is_literal_placeholder)."""
    param = param.strip().strip(";")
    if not param or param == "...":
        return param, False
    if param[0] in "\"'" or param[0].isdigit():
        # Example call, not a signature: actor:AddBlood(1, 'head').
        return f"arg{index + 1}", True
    name, sep, default = param.partition("=")
    tokens = name.replace("*", " ").replace("&", " ").split()
    while len(tokens) > 1 and (tokens[0] in PARAM_TYPES
                               or tokens[0][0].isupper()
                               or "::" in tokens[0]):
        tokens.pop(0)
    display = tokens[-1] if tokens else f"arg{index + 1}"
    if not IDENT.match(display):
        return f"arg{index + 1}", True
    if sep and IDENT.match(default.strip()):
        display = f"{display} = {default.strip()}"
    return display, False


def clean_params(params: str) -> tuple[str, int]:
    """Normalise a documented parameter list; returns (text, literals).

    Optional groups keep their brackets: `userId [, actionId ]`
    becomes `userId[, actionId]`.
    """
    segments, depth, current = [], 0, ""
    for ch in params:
        if ch in "({":
            depth += 1
        elif ch in ")}":
            depth -= 1
        if ch == "," and depth == 0:
            segments.append(current)
            current = ""
        else:
            current += ch
    segments.append(current)

    cleaned, literals, index = [], 0, 0
    for segment in segments:
        # Brackets keep their side of the parameter: the `[` in
        # `userId [, actionId ]` trails userId, so joining with
        # ", " rebuilds `userId[, actionId]`.
        m = re.match(r"\s*(\[*)\s*(.*?)\s*([\[\]]*)\s*$", segment)
        lead, core, trail = m.group(1), m.group(2), m.group(3)
        if not core:
            if lead or trail:
                cleaned.append(lead + trail)
            continue
        display, literal = clean_param(core, index)
        literals += literal
        index += 1
        cleaned.append(f"{lead}{display}{trail}")
    text = ", ".join(cleaned)
    # The docs occasionally drop a closing bracket.
    text += "]" * max(0, text.count("[") - text.count("]"))
    return text, literals


def parse_syntax(text: str, method: str) -> list[tuple[str, str, str, int]]:
    """(receiver, separator, params, literal_count) per Syntax line
    that actually names `method` (docs copy-paste errors name others)."""
    found = []
    for raw in SYNTAX_LINE.findall(text):
        line = strip_tags(raw)
        m = re.search(
            rf"(?:([A-Za-z_]\w*)\s*([.:])\s*)?{re.escape(method)}\s*\(", line)
        if not m:
            continue
        # Balanced-paren parameter list; prose may follow the call.
        start, depth, end = m.end(), 1, None
        for i in range(start, len(line)):
            if line[i] == "(":
                depth += 1
            elif line[i] == ")":
                depth -= 1
                if depth == 0:
                    end = i
                    break
        if end is None:
            continue
        params, literals = clean_params(line[start:end])
        found.append((m.group(1) or "", m.group(2) or ".", params, literals))
    return found


def param_table_names(text: str) -> list[str]:
    names = []
    for cell in PARAM_CELL.findall(text):
        raw = strip_tags(cell)
        if raw in ("Parameters", "pH"):
            continue
        # Cells carry C++ types too: "float bloodDelta".
        name, literal = clean_param(raw, len(names))
        if not literal and name not in names:
            names.append(name)
    return names


def script_bind_signature(table: str, method: str, text: str) -> str:
    candidates = parse_syntax(text, method)
    table_params = param_table_names(text)
    if candidates:
        # Fewest literal placeholders, then most parameters, then longest.
        receiver, sep, params, literals = max(
            candidates,
            key=lambda c: (-c[3], c[2].count(",") + bool(c[2]), len(c[2])))
        if literals and table_params:
            params = ", ".join(table_params)
        elif not params and table_params:
            params = ", ".join(table_params)
    elif table_params:
        receiver, sep, params = "", ".", ", ".join(table_params)
    else:
        receiver, sep, params = "", ".", "..."

    instance = OBJECT_INSTANCES.get(table)
    if instance and (not receiver or receiver in INSTANCE_TABLES
                     or receiver == table):
        prefix = f"{instance}:"
    elif receiver and INSTANCE_TABLES.get(receiver, receiver) == table \
            and sep == ":":
        prefix = f"{receiver}:"
    else:
        prefix = f"{table}."
    return f"{prefix}{method}({params})"


def load_script_bind(path: Path) -> list[dict]:
    """Parse a script_bind HTML tree (or one page, or a checkout root
    containing a `script_bind_*` directory)."""
    if path.is_file():
        pages = [path]
    else:
        pages = sorted(p for p in path.glob("*.html") if PAGE_NAME.match(p.name))
        if not pages:
            for sub in sorted(path.glob("script_bind_*")):
                if sub.is_dir():
                    pages = sorted(
                        p for p in sub.glob("*.html") if PAGE_NAME.match(p.name))
                    if pages:
                        break
    if not pages:
        sys.exit(f"{path}: no script_bind method pages "
                 "(*__<Method>@IFunctionHandler*.html) found")
    entries = []
    for page in pages:
        m = PAGE_NAME.match(page.name)
        if not m:
            continue
        cls, method = m.group("cls"), m.group("method")
        table = class_to_table(cls)
        if method in SKIP_METHODS or method in (table, cls) \
                or not IDENT.match(table):
            continue
        text = page.read_text(encoding="utf-8", errors="replace")
        entries.append(entry(
            table, method, script_bind_signature(table, method, text),
            source="script_bind"))
    return entries


# --- lua_dump_state ---------------------------------------------------

DUMP_PREFIX = re.compile(r"^\[\s*\d+\]\s?")
DUMP_TABLE = re.compile(r"^(\s*)([A-Za-z_]\w*)\s*=\s*\{\s*$")
DUMP_CLOSE = re.compile(r"^(\s*)\}\s*$")
DUMP_FUNCTION = re.compile(r"^(\s*)([A-Za-z_]\w*)\(\)\s*$")


def load_lua_state(path: Path) -> set[tuple[str, str]]:
    """(table, function) pairs from top-level tables of a state dump.

    Handles both dump shapes: `LuaState_Sorted.txt` (plain indented)
    and `luastate.txt` (`[  104] ` line-number prefixes). Nested
    tables and bare globals are ignored.
    """
    pairs = set()
    stack: list[tuple[int, str]] = []
    for raw in path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = DUMP_PREFIX.sub("", raw.rstrip())
        if m := DUMP_TABLE.match(line):
            indent = len(m.group(1).expandtabs())
            while stack and stack[-1][0] >= indent:
                stack.pop()
            stack.append((indent, m.group(2)))
        elif m := DUMP_CLOSE.match(line):
            indent = len(m.group(1).expandtabs())
            while stack and stack[-1][0] >= indent:
                stack.pop()
        elif m := DUMP_FUNCTION.match(line):
            if len(stack) == 1:
                pairs.add((stack[0][1], m.group(2)))
    return pairs


def apply_lua_state(rows: list[dict], pairs: set[tuple[str, str]]) -> list[dict]:
    """Confirm rows the dump proves exist; add dump-only functions of
    known global tables. Object tables are skipped (see module doc)."""
    known_tables = {r["table"] for r in rows} - set(OBJECT_INSTANCES)
    by_key = {(r["table"], r["name"]): r for r in rows}
    added = []
    for table, name in sorted(pairs):
        if table not in known_tables:
            continue
        row = by_key.get((table, name))
        if row is not None:
            row["confirmed"] = True
        elif name[0].isupper() or name.startswith("_"):
            # Lowercase dump members are values/callbacks, not binds
            # (Trace.max_trace_level), never new API functions.
            added.append(entry(table, name, f"{table}.{name}(...)",
                               confirmed=True, source="lua_state"))
    return merge_entries(rows + added) if added else rows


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
    parser.add_argument("tsv", nargs="*", type=Path,
                        help="vanilla/manual TSV inputs")
    parser.add_argument("--script-bind", type=Path,
                        help="script_bind HTML directory (or checkout root)")
    parser.add_argument("--lua-state", type=Path,
                        help="lua_dump_state dump (LuaState_Sorted.txt)")
    parser.add_argument(
        "--file",
        type=Path,
        default=Path(__file__).parent.parent / "crates/modforge-parse/src/lua_api.rs",
    )
    args = parser.parse_args()
    if not args.tsv and not args.script_bind:
        parser.error("give at least one TSV or --script-bind DIR")

    entries: list[dict] = []
    counts = {}
    for tsv in args.tsv:
        loaded = load_tsv(tsv)
        counts[f"tsv:{tsv.name}"] = len(loaded)
        entries += loaded
    if args.script_bind:
        loaded = load_script_bind(args.script_bind)
        counts["script_bind pages"] = len(loaded)
        entries += loaded
    rows = merge_entries(entries)
    if args.lua_state:
        pairs = load_lua_state(args.lua_state)
        before = len(rows)
        rows = apply_lua_state(rows, pairs)
        counts["lua_state pairs"] = len(pairs)
        counts["lua_state added"] = len(rows) - before
    if not rows:
        sys.exit("no usable rows from inputs")

    source = args.file.read_text(encoding="utf-8")
    begin = source.index(BEGIN)
    end = source.index(END) + len(END)
    args.file.write_text(source[:begin] + render(rows) + source[end:],
                         encoding="utf-8")
    confirmed = sum(r["confirmed"] for r in rows)
    detail = ", ".join(f"{k}={v}" for k, v in counts.items())
    print(f"wrote {len(rows)} functions / {len({r['table'] for r in rows})} "
          f"tables ({confirmed} confirmed) to {args.file} [{detail}]")


if __name__ == "__main__":
    main()
