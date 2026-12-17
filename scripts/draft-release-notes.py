#!/usr/bin/env python3
"""Draft release notes from commits since the last tag.

Prints a Markdown changelog section to stdout for a human to
edit into docs/release-notes.md (or the GitHub release). Never
publishes anything. Usage:

    python3 scripts/draft-release-notes.py [since-ref]

Default since-ref is the newest v* tag reachable from HEAD.
"""
import subprocess
import sys


def git(*args):
    return subprocess.run(
        ["git", *args], capture_output=True, text=True, check=True
    ).stdout.strip()


def main():
    if len(sys.argv) > 2:
        print(__doc__)
        return 2
    if len(sys.argv) == 2:
        since = sys.argv[1]
    else:
        try:
            since = git("describe", "--tags", "--abbrev=0", "--match", "v*")
        except subprocess.CalledProcessError:
            since = git("rev-list", "--max-parents=0", "HEAD")
    log = git("log", "--reverse", "--format=%s", f"{since}..HEAD")
    subjects = [
        s
        for s in log.splitlines()
        if s
        and not s.startswith(("[Release]", "[Testing]", "Merge ", "Bump version"))
    ]
    print(f"## Changes since {since}\n")
    if not subjects:
        print("- (no changes)")
    for subject in subjects:
        print(f"- {subject}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
