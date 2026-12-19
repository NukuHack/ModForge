#!/usr/bin/env python3
"""Compare line coverage between two lcov reports; flag a drop.

Used by the weekly coverage workflow (.github/workflows/coverage.yml):
the current run's lcov.info is compared against the most recent
previous run's lcov artifact, so a coverage regression is a red run
plus a tracking issue instead of a number nobody reads. Reporting
only — this never gates a push or a release.

    python3 scripts/coverage-trend.py --current lcov.info \
        --previous prev/lcov.info [--threshold 1.0] \
        [--core-prefix crates/modforge-core/]

Prints a Markdown table (total and core-crate line coverage, previous
vs current, delta in percentage points) to stdout. Exit codes:
0 = no drop beyond the threshold, 1 = core (or total, when no core
files are present) dropped by more than --threshold percentage
points, 2 = unreadable/empty input. Stdlib only.
"""
import argparse
import sys


def parse_lcov(path):
    """Return {source_path: (lines_found, lines_hit)} from an lcov file.

    Only SF/LF/LH records matter here; a file repeated across records
    (multiple test binaries) keeps the best hit count, matching how
    cargo-llvm-cov merges before writing, so this is just defensive.
    """
    files = {}
    source = None
    found = hit = 0
    with open(path, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            line = line.strip()
            if line.startswith("SF:"):
                source = line[3:]
                found = hit = 0
            elif line.startswith("LF:"):
                found = int(line[3:] or 0)
            elif line.startswith("LH:"):
                hit = int(line[3:] or 0)
            elif line == "end_of_record" and source is not None:
                old_found, old_hit = files.get(source, (0, 0))
                files[source] = (max(old_found, found), max(old_hit, hit))
                source = None
    return files


def totals(files, prefix=None):
    """(found, hit) summed over files whose path contains prefix."""
    found = hit = 0
    for path, (file_found, file_hit) in files.items():
        # lcov paths may be absolute (runner workspace) or relative;
        # a substring match on the crate path works for both.
        if prefix is None or prefix in path.replace("\\", "/"):
            found += file_found
            hit += file_hit
    return found, hit


def percent(found, hit):
    return 100.0 * hit / found if found else None


def row(label, previous, current):
    prev_pct = percent(*previous)
    curr_pct = percent(*current)
    if prev_pct is None or curr_pct is None:
        return f"| {label} | n/a | n/a | n/a |", None
    delta = curr_pct - prev_pct
    return (
        f"| {label} | {prev_pct:.2f}% ({previous[1]}/{previous[0]}) "
        f"| {curr_pct:.2f}% ({current[1]}/{current[0]}) | {delta:+.2f} pp |",
        delta,
    )


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Flag a line-coverage drop between two lcov reports."
    )
    parser.add_argument("--current", required=True, help="current lcov.info")
    parser.add_argument("--previous", required=True, help="previous lcov.info")
    parser.add_argument(
        "--threshold",
        type=float,
        default=1.0,
        help="drop in percentage points that counts as a regression "
        "(strictly greater; default 1.0)",
    )
    parser.add_argument(
        "--core-prefix",
        default="crates/modforge-core/",
        help="path substring identifying the core crate "
        "(default crates/modforge-core/)",
    )
    args = parser.parse_args(argv)

    try:
        current = parse_lcov(args.current)
        previous = parse_lcov(args.previous)
    except (OSError, ValueError) as error:
        print(f"coverage-trend: cannot parse lcov input: {error}", file=sys.stderr)
        return 2
    if not current or not previous:
        print("coverage-trend: empty lcov input", file=sys.stderr)
        return 2

    print("## Coverage trend (line coverage vs previous run)")
    print()
    print("| Scope | Previous | Current | Delta |")
    print("|---|---|---|---|")
    total_row, total_delta = row(
        "Total", totals(previous), totals(current)
    )
    print(total_row)
    core_row, core_delta = row(
        "Core (`modforge-core`)",
        totals(previous, args.core_prefix),
        totals(current, args.core_prefix),
    )
    print(core_row)
    print()

    # Core is the gated scope: GUI coverage swings with page churn,
    # core is where the tested logic lives. Fall back to total only
    # when neither report contains core files (layout changed).
    scope, delta = ("core", core_delta) if core_delta is not None else ("total", total_delta)
    if delta is None:
        print("No comparable line counts; not flagging.")
        return 0
    if delta < -args.threshold:
        print(
            f"**Regression:** {scope} line coverage dropped {-delta:.2f} pp, "
            f"beyond the {args.threshold:.2f} pp threshold."
        )
        return 1
    print(
        f"No regression: {scope} delta {delta:+.2f} pp is within the "
        f"{args.threshold:.2f} pp threshold."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
