#!/usr/bin/env python3
"""Extract a Lua API TSV from the game's own scripts (Scripts.pak).

The official ScriptBind documentation ships only with the Modding Tools,
but the retail `Data/Scripts.pak` (a zip; an extracted folder zipped up
works too) contains 290 vanilla Lua files whose call sites prove which
API functions exist and how they are called:

- `Table.Function(...)` dot calls on capitalised receivers that are not
  Lua tables defined in the scripts themselves (entity classes, utility
  tables like VectorUtils) are engine binds.
- `soul:Method(...)`, `actor:Method(...)` etc. colon calls on variables
  named after their object type map to that type's method table
  (see OBJECT_RECEIVERS). Their signatures keep the colon form.
- Signatures are inferred: arity range across call sites (extra args
  shown optional), parameter names from the most common identifier
  passed in that position, `argN` when nothing stands out.
- A few functions mods need but vanilla never calls (the entry-point
  template's LogAlways / LoadScript / RegisterEventSystemListener, and
  AddCCommand) are added manually at the bottom.

Optionally pass Entities.zip (the `.ent` files from the game data) as a
second argument: entity class names from it are excluded as receivers,
since calls on them are Lua-side, not engine binds.

This only finds functions vanilla actually uses (~440), not the full
documented API. The generator merges this TSV (committed snapshot:
`scripts/lua-api-vanilla.tsv`) with the official script_bind docs and
a lua_dump_state dump; documented signatures win, vanilla call sites
confirm existence and rank completions.

Usage:
    python3 scripts/extract-lua-api.py Scripts.pak [Entities.zip] \
        > scripts/lua-api-vanilla.tsv
    python3 scripts/gen-lua-api.py scripts/lua-api-vanilla.tsv \
        --script-bind ../kcd2-mod-docs/script_bind_2025_01_14 \
        --lua-state ../kcd2-mod-docs/lua_dump_state/LuaState_Sorted.txt
"""

import collections
import re
import sys
import zipfile
from pathlib import Path

# Colon-call variable names that reliably indicate the object type.
OBJECT_RECEIVERS = {
    "soul": "Soul",
    "actor": "Actor",
    "human": "Human",
    "item": "Item",
    "inventory": "Inventory",
    "player": "Player",
    "entity": "Entity",
    "user": "Entity",
    "lockBase": "LockBase",
    "dog": "Dog",
    "horse": "Horse",
    "stash": "Stash",
    "animDoor": "AnimDoor",
    "interactiveObject": "InteractiveObject",
    "interactionTrigger": "InteractionTrigger",
    "game": "GameRules",
}

# Capitalised receivers that are Lua-side, not engine binds: entity
# Client/Server callback tables, a Lua list helper, a Lua base class.
EXCLUDED_RECEIVERS = {"Client", "Server", "List", "AnimObjectBase"}

# (table, function, signature, summary) — used by mods / the entry-point
# template but never called from vanilla scripts.
MANUAL = [
    ("Script", "LoadScript", "Script.LoadScript(path)",
     "Loads and executes another Lua script file."),
    ("System", "AddCCommand", "System.AddCCommand(name, command, help)",
     "Adds a console command."),
    ("System", "LogAlways", "System.LogAlways(message)",
     "Writes a message to the game log, even in release builds."),
    ("UIAction", "RegisterEventSystemListener",
     "UIAction.RegisterEventSystemListener(table, system, event, callback)",
     "Registers a callback for a system event such as OnGameplayStarted."),
]

CALL = re.compile(r"\b([A-Za-z_]\w*)\s*([.:])\s*([A-Za-z_]\w*)\s*\(")
IDENT = re.compile(r"[A-Za-z_]\w*\Z")


def strip_strings_comments(src: str) -> str:
    """Blank out strings/comments, keeping offsets and newlines. A string
    becomes `S` plus spaces so argument counting still sees it."""
    out = []
    i, n = 0, len(src)
    while i < n:
        if src.startswith("--", i):
            m = re.match(r"--\[(=*)\[", src[i:])
            if m:
                close = "]" + m.group(1) + "]"
                end = src.find(close, i + m.end())
                seg = src[i:] if end < 0 else src[i:end + len(close)]
                out.append("".join("\n" if c == "\n" else " " for c in seg))
                i += len(seg)
                continue
            end = src.find("\n", i)
            end = n if end < 0 else end
            out.append(" " * (end - i))
            i = end
            continue
        c = src[i]
        if c in "\"'":
            j = i + 1
            while j < n and src[j] != c and src[j] != "\n":
                if src[j] == "\\":
                    j += 1
                j += 1
            j = min(j + 1, n)
            out.append("S" + " " * (j - i - 1))
            i = j
            continue
        m = re.match(r"\[(=*)\[", src[i:])
        if m:
            close = "]" + m.group(1) + "]"
            end = src.find(close, i + m.end())
            if end >= 0:
                seg = src[i:end + len(close)]
                out.append("S" + "".join("\n" if ch == "\n" else " " for ch in seg[1:]))
                i += len(seg)
                continue
        out.append(c)
        i += 1
    return "".join(out)


def call_args(src: str, open_idx: int) -> list[str] | None:
    """Argument texts of the call whose `(` is at open_idx."""
    depth = 0
    args = []
    arg_start = open_idx + 1
    i = open_idx
    while i < len(src):
        c = src[i]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
            if depth == 0:
                args.append(src[arg_start:i])
                return args if src[open_idx + 1:i].strip() else []
        elif c == "," and depth == 1:
            args.append(src[arg_start:i])
            arg_start = i + 1
        i += 1
    return None


def read_lua_files(path: Path) -> dict[str, str]:
    files = {}
    with zipfile.ZipFile(path) as z:
        for info in z.infolist():
            if info.filename.lower().endswith(".lua"):
                files[info.filename] = strip_strings_comments(
                    z.read(info).decode("utf-8", "replace"))
    return files


def entity_class_names(path: Path) -> set[str]:
    names = set()
    with zipfile.ZipFile(path) as z:
        for info in z.infolist():
            if info.filename.lower().endswith(".ent"):
                text = z.read(info).decode("utf-8", "replace")
                m = re.search(r'Name\s*=\s*"([^"]+)"', text)
                if m:
                    names.add(m.group(1))
    return names


def signature(prefix: str, arities: collections.Counter,
              argnames: dict[int, collections.Counter]) -> str:
    if not arities:
        return f"{prefix}(...)"
    lo, hi = min(arities), max(arities)
    params = []
    for idx in range(hi):
        name = f"arg{idx + 1}"
        if idx in argnames:
            candidate, count = argnames[idx].most_common(1)[0]
            if count >= 2 or sum(argnames[idx].values()) == 1:
                name = candidate
        params.append(name)
    if lo == hi:
        return f"{prefix}({', '.join(params)})"
    required = ", ".join(params[:lo])
    optional = ", ".join(params[lo:])
    if required:
        return f"{prefix}({required}[, {optional}])"
    return f"{prefix}([{optional}])"


def main() -> None:
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    files = read_lua_files(Path(sys.argv[1]))
    if not files:
        sys.exit("no .lua files in archive")
    excluded = set(EXCLUDED_RECEIVERS)
    if len(sys.argv) == 3:
        excluded |= entity_class_names(Path(sys.argv[2]))

    # Lua-side definitions: entity classes and utility tables defined at
    # column 0, plus every `function Table.Name` / `Table.Name = function`.
    defined = set()
    lua_tables = set()
    for src in files.values():
        for m in re.finditer(r"\bfunction\s+([A-Za-z_]\w*)\s*[.:]\s*([A-Za-z_]\w*)\s*\(", src):
            defined.add((m.group(1), m.group(2)))
        for m in re.finditer(r"(?m)^([A-Za-z_]\w*)\s*=\s*\{", src):
            lua_tables.add(m.group(1))
        for m in re.finditer(r"\b([A-Za-z_]\w*)\.([A-Za-z_]\w*)\s*=\s*function\s*\(", src):
            defined.add((m.group(1), m.group(2)))

    # (table, name, colon?) -> call count, arities, arg names
    calls: collections.Counter = collections.Counter()
    arities: dict = collections.defaultdict(collections.Counter)
    argnames: dict = collections.defaultdict(
        lambda: collections.defaultdict(collections.Counter))
    for src in files.values():
        for m in CALL.finditer(src):
            recv, sep, name = m.groups()
            if sep == ".":
                if (recv in lua_tables or recv in excluded
                        or (recv, name) in defined or not recv[0].isupper()):
                    continue
                key = (recv, name, False)
            else:
                table = OBJECT_RECEIVERS.get(recv)
                if table is None or (recv, name) in defined:
                    continue
                key = (table, name, True)
            calls[key] += 1
            args = call_args(src, m.end() - 1)
            if args is not None:
                arities[key][len(args)] += 1
                for idx, arg in enumerate(args):
                    arg = arg.strip()
                    if IDENT.match(arg) and arg not in ("S", "true", "false", "nil") and not arg.startswith("__"):
                        argnames[key][idx][arg] += 1

    rows = {}
    for (table, name, colon), count in calls.items():
        # Colon signatures use the conventional variable name, e.g. soul:
        recv = next((r for r, t in OBJECT_RECEIVERS.items() if t == table), table)
        prefix = f"{recv}:{name}" if colon else f"{table}.{name}"
        sig = signature(prefix, arities[(table, name, colon)],
                        argnames[(table, name, colon)])
        rows[(table, name)] = (table, name, sig, "", "y", count)
    for table, name, sig, summary in MANUAL:
        rows.setdefault((table, name), (table, name, sig, summary, "y", 0))

    out = ["table\tfunction\tsignature\tsummary\tconfirmed\tuses"]
    for key in sorted(rows):
        out.append("\t".join(str(v) for v in rows[key]))
    print("\n".join(out))
    print(f"# {len(rows)} functions / {len({k[0] for k in rows})} tables "
          f"from {len(files)} vanilla Lua files", file=sys.stderr)


if __name__ == "__main__":
    main()
