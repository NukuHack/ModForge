#!/usr/bin/env python3
"""One-command game-patch re-audit (docs/README.md#after-a-kcd2-game-patch checklist).

After a KCD2 patch, against the updated game data:

  1. `--scan-paks --diff <snapshot>`  — new parse failures vs the
     pre-patch snapshot (exit 1 there means failures to investigate;
     this script still runs the audit, then fails overall).
  2. `--scan-paks --audit-unused --json` — accepted-but-unused data /
     novel shapes, summarised against the expected baseline: only
     the two vanilla-malformed CommandExecutor files flagged.

    python3 scripts/game-patch-reaudit.py [GAME_OR_DATA_DIR] \
        [--snapshot pre-patch.json] [--binary PATH] \
        [--expected-flagged 2] [--write-snapshot NEW.json] [--dry-run]

GAME_OR_DATA_DIR is optional when a game dir is configured in
ModForge (the binary resolves it). --snapshot defaults to
./pre-patch.json when that file exists; without a snapshot the diff
step is skipped with a note, the audit still runs. --binary defaults
to $MODFORGE_BIN, then target/release/ModForge, target/debug/ModForge,
then ModForge/modforge on PATH. --write-snapshot re-baselines, but
only after both steps pass, and only to the path given — it never
overwrites the snapshot the diff just compared against unless you
point it there yourself after reading the summary.

Exit codes: 0 = diff clean and flagged count matches the expected
baseline, 1 = new parse failures and/or audit differs from baseline,
2 = usage/setup error (no binary, missing explicit snapshot, audit
output not JSON). Stdlib only; writes nothing unless asked.
"""
import argparse
import json
import os
import shutil
import subprocess
import sys


def find_binary(explicit):
    if explicit:
        return explicit if os.path.isfile(explicit) or shutil.which(explicit) else None
    env = os.environ.get("MODFORGE_BIN")
    if env:
        return env if os.path.isfile(env) or shutil.which(env) else None
    for candidate in ("target/release/ModForge", "target/debug/ModForge"):
        if os.path.isfile(candidate):
            return candidate
    return shutil.which("ModForge") or shutil.which("modforge")


def run(command, dry_run, capture=False):
    print("+", " ".join(command), flush=True)
    if dry_run:
        return 0, ""
    result = subprocess.run(
        command,
        text=True,
        stdout=subprocess.PIPE if capture else None,
        stderr=subprocess.STDOUT if capture else None,
    )
    return result.returncode, result.stdout or ""


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Game-patch re-audit: --diff, then --audit-unused, "
        "summarised against the expected vanilla-malformed baseline."
    )
    parser.add_argument(
        "path",
        nargs="?",
        help="game dir or Data dir (default: ModForge's configured game dir)",
    )
    parser.add_argument(
        "--snapshot",
        help="pre-patch snapshot JSON to diff against "
        "(default: ./pre-patch.json if it exists)",
    )
    parser.add_argument("--binary", help="ModForge binary (default: see docstring)")
    parser.add_argument(
        "--expected-flagged",
        type=int,
        default=2,
        help="expected --audit-unused flagged_files baseline "
        "(default 2: the vanilla-malformed CommandExecutor files)",
    )
    parser.add_argument(
        "--write-snapshot",
        metavar="FILE",
        help="after a clean diff+audit, write a fresh snapshot to FILE "
        "(re-baseline for the next patch)",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="print the commands that would run, run nothing",
    )
    args = parser.parse_args(argv)

    binary = find_binary(args.binary)
    if binary is None and not args.dry_run:
        print(
            "game-patch-reaudit: no ModForge binary found "
            "(--binary, $MODFORGE_BIN, target/release/ModForge, or PATH)",
            file=sys.stderr,
        )
        return 2
    binary = binary or "ModForge"

    snapshot = args.snapshot
    if snapshot is None and os.path.isfile("pre-patch.json"):
        snapshot = "pre-patch.json"
    if snapshot is not None and not os.path.isfile(snapshot) and not args.dry_run:
        print(f"game-patch-reaudit: snapshot not found: {snapshot}", file=sys.stderr)
        return 2

    base = [binary, "--scan-paks"] + ([args.path] if args.path else [])
    failures = []

    # Step 1: diff vs pre-patch snapshot. Exit 1 = new parse failures
    # (a finding, not a setup error): note it and still audit.
    if snapshot is not None:
        code, _ = run(base + ["--diff", snapshot], args.dry_run)
        if code == 1:
            failures.append("new parse failures vs snapshot (see diff output above)")
        elif code != 0:
            print(f"game-patch-reaudit: --diff exited {code}", file=sys.stderr)
            return 2
    else:
        print("No snapshot (./pre-patch.json absent, --snapshot not given): "
              "skipping --diff, audit only.")

    # Step 2: audit, machine-readable so the summary is exact.
    code, output = run(base + ["--audit-unused", "--json"], args.dry_run, capture=True)
    if args.dry_run:
        if args.write_snapshot:
            run(base + ["--snapshot", args.write_snapshot], dry_run=True)
        print("Dry run: nothing executed.")
        return 0
    if code != 0:
        print(output, end="")
        print(f"game-patch-reaudit: --audit-unused exited {code}", file=sys.stderr)
        return 2
    try:
        audit = json.loads(output)
        flagged = audit["flagged_files"]
        findings = audit["findings"]
    except (ValueError, KeyError, TypeError) as error:
        print(output, end="")
        print(f"game-patch-reaudit: audit output is not the expected JSON: {error}",
              file=sys.stderr)
        return 2

    print()
    print("## Game-patch re-audit summary")
    print(f"- Diff: {'skipped (no snapshot)' if snapshot is None else snapshot}")
    print(f"- Audit: {audit.get('sources', '?')} source(s), "
          f"{audit.get('checked', '?')} candidate file(s) checked, "
          f"{audit.get('used', '?')} already used, {flagged} flagged "
          f"(expected {args.expected_flagged} vanilla-malformed)")
    for finding in findings:
        examples = ", ".join(finding.get("examples", []))
        print(f"  - [{finding.get('category', '?')}] "
              f"{finding.get('count', '?')} × {finding.get('signature', '?')}"
              + (f" — e.g. {examples}" if examples else ""))
    if flagged != args.expected_flagged:
        failures.append(
            f"audit flagged {flagged} file(s), expected {args.expected_flagged} "
            "— widen the known-shape registries (formats.rs/adb.rs/material.rs) "
            "from the findings above, rerun until back to baseline, add tests"
        )

    if failures:
        print()
        for failure in failures:
            print(f"FAIL: {failure}")
        return 1

    if args.write_snapshot:
        code, _ = run(base + ["--snapshot", args.write_snapshot], dry_run=False)
        if code != 0:
            print(f"game-patch-reaudit: --snapshot exited {code}", file=sys.stderr)
            return 2
    print()
    print("OK: no new parse failures, audit at the expected baseline.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
